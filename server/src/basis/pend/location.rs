//! Exact branch discovery through the original stable pool.

use core::{
    any::{Any, TypeId},
    num::NonZeroU64,
    ptr,
};

use crate::utils::{
    allocator::treaty::pool::{self, Pool, Stable, StableKey},
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnAcquireError, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    Error,
    branch::{AncestryLocator, EdgeMaterial, NodeAccess},
    holding::PositionRef,
    record::Pend,
    reference::PendRef,
};

/// A typed shared supply, borrowed once by all its published branches.
pub struct PendPool<Permit: 'static> {
    pub(super) records: &'static Pool<'static, Stable<Pend<Permit>>>,
    pub(super) scope: PoolScope,
}

impl<Permit: Copy + Send + Sync + 'static> PendPool<Permit> {
    /// Snapshot only. The sole boot issuer preflights its private supplies
    /// before exposing any bindings or releasing another processor.
    pub(crate) fn free_records(
        &self,
    ) -> Result<usize, crate::utils::allocator::treaty::pool::Error> {
        Ok(self.records.capacity()?.free)
    }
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
        let key = self
            .position_key(original.coordinates, original.sequence)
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
        self.detach_managed_position_held(held, original.coordinates, original.sequence, |held| {
            let reference = &position.reference(held, generation).ok()?.0;
            (reference.get().locator == original).then_some(reference)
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
        Ok(NodeAccess::new(ancestry, state))
    }

    fn retain(
        &'static self,
        original: PendLocator,
        held: &mut TurnAccess<'_>,
    ) -> Result<PendRef, Error> {
        let reference = self
            .retain_planned(held, |record| record.node.locator == original)
            .map_err(lookup_error)?;
        Ok(PendRef(reference.project(|record| &record.node)))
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

/// A weak locator never retains or contains an object address in a
/// reclaimable group. The real pool and publication identify its generation.
#[derive(Clone, Copy)]
pub(in crate::basis) struct PendLocator {
    scope: &'static PoolScope,
    coordinates: (u32, u32),
    sequence: NonZeroU64,
}

impl PendLocator {
    pub(super) fn pooled(scope: &'static PoolScope, key: StableKey<'static>) -> Self {
        assert_eq!(key.scope(), scope.records.identity_scope());
        Self {
            scope,
            coordinates: key.coordinates(),
            sequence: key.publication(),
        }
    }

    pub(super) fn belongs_to(self, scope: &PoolScope) -> bool {
        ptr::eq(self.scope, scope)
    }

    pub(super) fn id(self) -> PendId {
        PendId {
            scope: self.scope.records.identity_scope(),
            sequence: self.sequence,
        }
    }

    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan_ancestry(plan).map(|_| ())
    }

    /// The original directory lookup retains the exact Node's reserved pin
    /// before exposing its immutable ancestry.
    pub(super) fn plan_ancestry(
        self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<AncestryLocator, Error> {
        self.scope
            .records
            .plan(self.coordinates, self.sequence, plan)
    }

    /// A founding root has no parent. Its retirement joins its actual
    /// storage directory, Node and publishing Origin, without a new edge.
    pub(in crate::basis) fn plan_root_retirement(
        self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.scope.records.plan_directory(plan);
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
        self.scope.records.detach_empty(self, held)?;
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
        self.scope
            .records
            .detach_holding(self, held, position, generation)
    }

    pub(super) fn edge_pool(self) -> &'static Pool<'static, EdgeMaterial> {
        self.scope.edge_pool()
    }

    pub(super) fn plan_edges(self, plan: &mut TurnPlan<'_, '_>) {
        let _ = self.edge_pool().plan(plan);
    }

    pub(super) fn check_edge_supply(
        self,
        held: &mut TurnAccess<'_>,
        count: usize,
    ) -> Result<(), Error> {
        self.edge_pool()
            .check_slots_held(held, count)
            .map_err(Error::Pool)
    }

    pub(super) fn get<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<NodeAccess<'a>, Error> {
        self.scope.records.branch(self, held)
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
        self.inspect(|node| {
            let Probe::Grant { require_holding } = probe;
            node.check_open()?;
            if require_holding && node.holding_count() == 0 {
                return Err(Error::Exhausted);
            }
            Ok(node.topology())
        })
    }

    pub(super) fn consume(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.get(held)?.consume()
    }

    pub(super) fn retain(self, held: &mut TurnAccess<'_>) -> Result<PendRef, Error> {
        self.get(held)?;
        self.scope.records.retain(self, held)
    }

    pub(super) fn has_permit<Permit: 'static>(self) -> bool {
        self.scope.records.permit_type() == TypeId::of::<Permit>()
    }

    pub(super) fn authority<Permit: Copy + 'static>(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Permit, Error> {
        let authority = self.scope.records.authority(self, held)?;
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
    Grant { require_holding: bool },
}
