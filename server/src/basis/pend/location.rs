//! Exact resident and pooled branch discovery without retained object addresses.

use core::{
    any::{Any, TypeId},
    num::NonZeroU64,
    ptr,
};

use crate::metal::{
    identity::treaty::Generation,
    memory::allocator::treaty::pool::{self, Pool, Stable, StableKey},
    sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    Error,
    branch::{AncestryLocator, EdgeMaterial, NodeAccess},
    holding::PositionRef,
    record::{Pend, ResidentStorage},
    reference::PendRef,
};

/// A typed shared supply, borrowed once by all its published branches.
pub struct PendPool<Permit: 'static> {
    pub(super) records: &'static Pool<'static, Stable<Pend<Permit>>>,
    pub(super) scope: PoolScope,
}

impl<Permit: Copy + Send + Sync + 'static> PendPool<Permit> {
    pub const fn new(
        records: &'static Pool<'static, Stable<Pend<Permit>>>,
        edges: &'static Pool<'static, EdgeMaterial>,
    ) -> Self {
        Self {
            records,
            scope: PoolScope { records, edges },
        }
    }
}

/// The actual shared Pool's type-erased lookup and edge supply. This is not
/// an instance directory: no record or per-instance forwarding state lives here.
pub(super) struct PoolScope {
    records: &'static dyn PoolLookup,
    edges: &'static dyn EdgeSupply,
}

impl PoolScope {
    pub(super) fn edge_pool(&self) -> &'static Pool<'static, EdgeMaterial> {
        self.edges.pool()
    }
}

// A weak branch location must stop at the actual supply interface.
// Following the concrete edge pool's type would recursively expand
// EdgeMaterial -> PendLocator -> PoolScope -> EdgeMaterial.
trait EdgeSupply: Sync {
    fn pool(&'static self) -> &'static Pool<'static, EdgeMaterial>;
}

impl EdgeSupply for Pool<'static, EdgeMaterial> {
    fn pool(&'static self) -> &'static Pool<'static, EdgeMaterial> {
        self
    }
}

trait PoolLookup: Sync {
    fn identity_scope(&self) -> usize;
    fn permit_type(&self) -> TypeId;
    fn plan_directory(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn detach_empty(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error>;
    fn detach_holding(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
        position: PositionRef,
        generation: Generation,
    ) -> Result<(), Error>;
    fn plan(
        &'static self,
        coordinates: (u32, u32),
        sequence: NonZeroU64,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<AncestryLocator, Error>;
    fn branch<'a>(
        &'static self,
        original: PendLocator,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<NodeAccess<'a>, Error>;
    fn retain(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<PendRef, Error>;
    fn authority<'a>(
        &'static self,
        original: PendLocator,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a dyn Any, Error>;
}

pub(super) fn lookup_error(error: pool::Error) -> Error {
    match error {
        pool::Error::Stale => Error::Receiver,
        pool::Error::Busy => Error::Acquire(TurnAcquireError::Busy),
        pool::Error::References => Error::References,
        other => Error::Pool(other),
    }
}

impl<Permit: Copy + Send + Sync + 'static> PoolLookup for Pool<'static, Stable<Pend<Permit>>> {
    fn identity_scope(&self) -> usize {
        ptr::from_ref(self).addr()
    }

    fn permit_type(&self) -> TypeId {
        TypeId::of::<Permit>()
    }

    fn plan_directory(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = Pool::plan(self, plan);
    }

    fn detach_empty(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let location = original.pooled_location().ok_or(Error::Receiver)?;
        let key = self
            .position_key(location.coordinates, original.sequence())
            .map_err(lookup_error)?;
        self.detach_managed_held::<()>(held, key, None)
            .map_err(lookup_error)
    }

    fn detach_holding(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
        position: PositionRef,
        generation: Generation,
    ) -> Result<(), Error> {
        let location = original.pooled_location().ok_or(Error::Receiver)?;
        self.detach_managed_position_held(held, location.coordinates, original.sequence(), |held| {
            match position.reference(held, generation).ok()? {
                PendRef::Pooled(reference) if reference.get().locator == original => {
                    Some(reference)
                }
                _ => None,
            }
        })
        .map_err(lookup_error)
    }

    fn plan(
        &'static self,
        coordinates: (u32, u32),
        sequence: NonZeroU64,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<AncestryLocator, Error> {
        let mut ancestry = None;
        self.plan_position(coordinates, sequence, plan, |record| {
            // The actual directory protects this immutable ancestry until
            // the reserved plan contribution keeps the complete value live.
            ancestry = Some(record.node.ancestry.topology());
            (record, &record.node.state)
        })
        .map_err(lookup_error)?;
        Ok(ancestry.expect("qualified original branch"))
    }

    fn branch<'a>(
        &'static self,
        original: PendLocator,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<NodeAccess<'a>, Error> {
        let (state, ancestry) = held
            .access_pinned(|view| {
                let record = view.downcast_ref::<Pend<Permit>>()?;
                (record.node.locator == original)
                    .then_some((&record.node.state, &record.node.ancestry))
            })
            .ok_or(Error::Protection)?;
        Ok(NodeAccess::pooled(ancestry, state))
    }

    fn retain(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<PendRef, Error> {
        let reference = self
            .retain_planned(held, |record| record.node.locator == original)
            .map_err(lookup_error)?;
        Ok(PendRef::Pooled(reference.project(|record| &record.node)))
    }

    fn authority<'a>(
        &'static self,
        original: PendLocator,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a dyn Any, Error> {
        let (state, permit) = held
            .access_pinned(|view| {
                let record = view.downcast_ref::<Pend<Permit>>()?;
                (record.node.locator == original).then_some((&record.node.state, &record.permit))
            })
            .ok_or(Error::Protection)?;
        if state.holding_count() == 0 {
            return Err(Error::Exhausted);
        }
        Ok(permit)
    }
}

/// Identity of one authorization instance, independent of receiving positions.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PendId {
    pub(super) scope: usize,
    pub(super) sequence: NonZeroU64,
}

pub(super) fn resident_sequence(generation: Generation) -> NonZeroU64 {
    generation.into()
}

// Resident generations occupy 32 bits; Pool publications occupy 62 bits.
// The reserved high bit distinguishes the two actual supply kinds without
// adding a discriminator word to every holding, edge and receipt.
const RESIDENT: u64 = 1 << 63;

#[derive(Clone, Copy)]
struct PooledLocation {
    scope: &'static PoolScope,
    coordinates: (u32, u32),
}

#[derive(Clone, Copy)]
union Source {
    resident: &'static dyn ResidentStorage,
    pooled: PooledLocation,
}

/// Weak discovery only. Both constructors retain genuine owner references;
/// neither contains an object pointer into a reclaimable Pool group.
#[derive(Clone, Copy)]
pub(in crate::basis) struct PendLocator {
    source: Source,
    sequence: NonZeroU64,
}

impl PendLocator {
    pub(super) fn resident(storage: &'static dyn ResidentStorage, generation: Generation) -> Self {
        Self {
            source: Source { resident: storage },
            sequence: NonZeroU64::new(resident_sequence(generation).get() | RESIDENT)
                .expect("tagged resident generation"),
        }
    }

    pub(super) fn pooled(scope: &'static PoolScope, key: StableKey<'static>) -> Self {
        assert_eq!(key.scope(), scope.records.identity_scope());
        let sequence = key.publication();
        assert_eq!(sequence.get() & RESIDENT, 0);
        Self {
            source: Source {
                pooled: PooledLocation {
                    scope,
                    coordinates: key.coordinates(),
                },
            },
            sequence,
        }
    }

    pub(super) fn sequence(self) -> NonZeroU64 {
        NonZeroU64::new(self.sequence.get() & !RESIDENT).expect("issued nonzero identity")
    }

    pub(super) fn resident_storage(self) -> Option<&'static dyn ResidentStorage> {
        if self.sequence.get() & RESIDENT != 0 {
            // SAFETY: only resident() sets this tag and initializes this member.
            Some(unsafe { self.source.resident })
        } else {
            None
        }
    }

    fn pooled_location(self) -> Option<PooledLocation> {
        if self.sequence.get() & RESIDENT == 0 {
            // SAFETY: only pooled() leaves the tag clear and initializes this member.
            Some(unsafe { self.source.pooled })
        } else {
            None
        }
    }

    pub(super) fn belongs_to(self, scope: &PoolScope) -> bool {
        self.pooled_location()
            .is_some_and(|location| ptr::eq(location.scope, scope))
    }

    pub(super) fn id(self) -> PendId {
        let scope = if let Some(location) = self.pooled_location() {
            location.scope.records.identity_scope()
        } else {
            self.resident_storage()
                .expect("resident source")
                .identity_scope()
        };
        PendId {
            scope,
            sequence: self.sequence(),
        }
    }

    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(location) = self.pooled_location() {
            location
                .scope
                .records
                .plan(location.coordinates, self.sequence(), plan)?;
            Ok(())
        } else {
            self.resident_storage()
                .expect("resident source")
                .plan(self.sequence(), plan)
        }
    }

    /// The pooled plan receives immutable ancestry from the same checked
    /// directory lookup that establishes the actual Node's reserved pin.
    pub(super) fn plan_ancestry(
        self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<AncestryLocator, Error> {
        if let Some(location) = self.pooled_location() {
            location
                .scope
                .records
                .plan(location.coordinates, self.sequence(), plan)
        } else {
            let resident = self.resident_storage().expect("resident source");
            resident.plan(self.sequence(), plan)?;
            resident.ancestry(self.sequence(), Probe::Topology)
        }
    }

    /// A founding root has no parent. Its retirement joins its actual
    /// storage directory, Node and publishing Origin, without a new edge.
    pub(in crate::basis) fn plan_root_retirement(
        self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        if let Some(location) = self.pooled_location() {
            location.scope.records.plan_directory(plan);
        }
        match self.plan_ancestry(plan)? {
            AncestryLocator::Origin(origin) => origin.plan(plan),
            AncestryLocator::Private => {}
            AncestryLocator::Derived(_) => return Err(Error::Receiver),
        }
        Ok(())
    }

    pub(in crate::basis) fn detach_empty_root(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let location = self.pooled_location().ok_or(Error::Protection)?;
        let node = self.get(held)?;
        if node.parent().is_some() {
            return Err(Error::Receiver);
        }
        if node.holding_count() != 0 || !node.can_reclaim() {
            return Err(Error::References);
        }
        let origin = node.origin();
        if let Some(origin) = origin {
            origin.check_reclaim(held)?;
        }
        location.scope.records.detach_empty(self, held)?;
        if let Some(origin) = origin {
            origin.release_root(held, self);
        }
        Ok(())
    }

    pub(super) fn detach_holding(
        self,
        held: &mut TurnAccess<'_>,
        position: PositionRef,
        generation: Generation,
    ) -> Result<(), Error> {
        let location = self.pooled_location().ok_or(Error::Protection)?;
        location
            .scope
            .records
            .detach_holding(self, held, position, generation)
    }

    pub(super) fn edge_pool(self) -> Option<&'static Pool<'static, EdgeMaterial>> {
        if let Some(location) = self.pooled_location() {
            Some(location.scope.edge_pool())
        } else {
            self.resident_storage()
                .expect("resident source")
                .edge_pool()
        }
    }

    pub(super) fn plan_edges(self, plan: &mut TurnPlan<'_, '_>) {
        if let Some(pool) = self.edge_pool() {
            let _ = pool.plan(plan);
        }
    }

    pub(super) fn check_edge_supply(
        self,
        held: &mut TurnAccess<'_>,
        count: usize,
    ) -> Result<(), Error> {
        if let Some(pool) = self.edge_pool() {
            pool.check_slots_held(held, count).map_err(Error::Pool)?;
        }
        Ok(())
    }

    pub(super) fn get<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<NodeAccess<'a>, Error> {
        if let Some(location) = self.pooled_location() {
            location.scope.records.branch(self, held)
        } else {
            self.resident_storage()
                .expect("resident source")
                .branch(held, self.sequence())
        }
    }

    pub(super) fn inspect<R>(
        self,
        inspect: impl FnOnce(&NodeAccess<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<1>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| inspect(&self.get(held)?))?
    }

    pub(super) fn is_shut(self) -> Result<bool, Error> {
        self.inspect(|node| Ok(node.check_open().is_err()))
    }

    pub(super) fn ancestry(self, probe: Probe) -> Result<AncestryLocator, Error> {
        if let Some(resident) = self.resident_storage() {
            return resident.ancestry(self.sequence(), probe);
        }
        self.inspect(|node| {
            if let Probe::Grant { require_holding } = probe {
                node.check_open()?;
                if require_holding && node.holding_count() == 0 {
                    return Err(Error::Exhausted);
                }
            }
            Ok(node.topology())
        })
    }

    pub(super) fn consume(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.get(held)?.consume()
    }

    pub(super) fn retain(self, held: &mut TurnAccess<'_>) -> Result<PendRef, Error> {
        self.get(held)?;
        if let Some(location) = self.pooled_location() {
            location.scope.records.retain(self, held)
        } else {
            PendRef::retain_resident(self)
        }
    }

    pub(super) fn has_permit<Permit: 'static>(self) -> bool {
        let actual = if let Some(location) = self.pooled_location() {
            location.scope.records.permit_type()
        } else {
            self.resident_storage()
                .expect("resident source")
                .permit_type()
        };
        actual == TypeId::of::<Permit>()
    }

    pub(super) fn authority<Permit: Copy + 'static>(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Permit, Error> {
        let authority = if let Some(location) = self.pooled_location() {
            location.scope.records.authority(self, held)?
        } else {
            self.resident_storage()
                .expect("resident source")
                .authority(held, self.sequence())?
        };
        authority
            .downcast_ref::<Permit>()
            .copied()
            .ok_or(Error::Receiver)
    }
}

impl PartialEq for PendLocator {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for PendLocator {}

pub(super) enum Probe {
    Topology,
    Grant { require_holding: bool },
}
