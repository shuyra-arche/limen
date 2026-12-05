//! Typed ledgers, permanent record anchors, and their supply and return.

use core::any::TypeId;
use core::{
    any::Any,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::memory::allocator::treaty::pool::{Detached, Pool, Stable, StableOwner};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    Error,
    branch::{Ancestry, AncestryLocator, EdgeMaterial, Node, NodeAccess, ResidentEdges},
    holding::{HoldingOwner, HoldingPosition},
    reference::{PendRef, RecordObservation},
};
use super::{
    branch::{self, BranchRevoker, Sweep},
    holding::{HeldPend, HoldingAccess, PositionRef},
};

pub(super) enum Admission {
    Open,
    Shut,
}

impl Admission {
    pub(super) fn check_open(&self) -> Result<(), Error> {
        match self {
            Self::Open => Ok(()),
            Self::Shut => Err(Error::Revoked),
        }
    }
}

/// One typed authorization record. Its common node and domain authority are
/// constructed and reclaimed together in the original supplier's storage.
pub struct Pend<Permit> {
    locator: PendLocator,
    node: Node,
    permit: Permit,
}

/// The counted common view can recover the exact original identity
/// without depending on the type of its authority.
pub(super) trait PendIdentity: Sync {
    fn locator(&self) -> PendLocator;
}

impl<Permit: Send + Sync> PendIdentity for Pend<Permit> {
    fn locator(&self) -> PendLocator {
        self.locator
    }
}

impl<Permit: Copy> Pend<Permit> {
    fn new(locator: PendLocator, permit: &Permit, ancestry: Ancestry) -> Self {
        Self {
            locator,
            node: Node::new(ancestry),
            permit: *permit,
        }
    }
}

/// Identity of the permission and holding ledger, independent of local slots.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct PendId {
    position: usize,
    generation: Generation,
}

/// A weak locator to one generation of a permanently supplied record.
#[derive(Clone, Copy)]
pub(in crate::basis) struct PendLocator {
    pub(super) storage: &'static dyn PendStorage,
    pub(super) generation: Generation,
    pub(super) depth: u8,
}

impl PartialEq for PendLocator {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for PendLocator {}

impl PendLocator {
    pub(super) fn id(self) -> PendId {
        PendId {
            position: ptr::from_ref(self.storage).addr(),
            generation: self.generation,
        }
    }

    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.storage.plan(self.generation, plan)
    }

    pub(super) fn plan_edges(self, plan: &mut TurnPlan<'_, '_>) {
        if let Some(pool) = self.storage.edge_pool() {
            let _ = pool.plan(plan);
        }
    }

    pub(super) fn check_edge_supply(
        self,
        held: &mut TurnAccess<'_>,
        count: usize,
    ) -> Result<(), Error> {
        if let Some(pool) = self.storage.edge_pool() {
            pool.check_slots_held(held, count).map_err(Error::Pool)?;
        }
        Ok(())
    }

    pub(super) fn consume(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.get(held)?.consume()
    }

    pub(super) fn has_permit<Permit: 'static>(self) -> bool {
        self.storage.permit_type() == TypeId::of::<Permit>()
    }

    pub(super) fn authority<Permit: Copy + 'static>(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Permit, Error> {
        self.storage
            .authority(held, self.generation)?
            .downcast_ref::<Permit>()
            .copied()
            .ok_or(Error::Receiver)
    }
}

pub(super) enum Probe {
    Topology,
    Grant { require_holding: bool },
}

/// A resident Pend can settle its holding without knowing the resource domain.
pub(super) trait PendStorage: Any + Sync {
    fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>>;
    fn plan(
        &'static self,
        generation: Generation,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error>;
    fn origin_held(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<Option<super::RootRef>, Error>;
    fn retain(
        &'static self,
        held: &mut TurnAccess<'_>,
        original: PendLocator,
    ) -> Result<PendRef, Error>;
    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<NodeAccess<'a>, Error>;
    fn is_shut(&'static self, generation: Generation) -> Result<bool, Error>;
    fn ancestry(
        &'static self,
        generation: Generation,
        probe: Probe,
    ) -> Result<AncestryLocator, Error>;
    fn references(&self) -> &AtomicUsize;
    fn observe(&'static self, generation: Generation) -> Result<RecordObservation, Error>;
    fn permit_type(&self) -> TypeId;
    fn authority<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a dyn Any, Error>;
}

impl<Permit: Copy + Send + Sync, Placement: Send + 'static> PendStorage
    for RecordStorage<Permit, Placement>
{
    fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>> {
        self.edges
    }

    fn plan(
        &'static self,
        generation: Generation,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        if self.pool.is_some() {
            // The protected original base owner can fund this plan directly.
            // In particular a contended Pool must not block discovery before
            // the complete Fast Turn can report Busy.
            self.state.acquire(|slot| {
                if slot.generation != Some(generation) {
                    return Err(Error::Receiver);
                }
                let Ledger::Pooled(Some(owner)) = &slot.ledger else {
                    return Err(Error::Receiver);
                };
                owner
                    .plan(plan, |record| (record, &record.node.state))
                    .map_err(|error| match error {
                        crate::metal::memory::allocator::treaty::pool::Error::Stale => {
                            Error::Receiver
                        }
                        other => Error::Pool(other),
                    })
            })?
        } else {
            RecordStorage::plan(self, plan);
            Ok(())
        }
    }

    fn origin_held(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<Option<super::RootRef>, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        Ok(slot.pend(generation)?.node.ancestry.origin())
    }

    fn retain(
        &'static self,
        held: &mut TurnAccess<'_>,
        original: PendLocator,
    ) -> Result<PendRef, Error> {
        if let Some(pool) = self.pool {
            let reference = pool
                .retain_planned(held, |record| record.locator == original)
                .map_err(|error| match error {
                    crate::metal::memory::allocator::treaty::pool::Error::References => {
                        Error::References
                    }
                    other => Error::Pool(other),
                })?;
            Ok(PendRef::Pooled(
                reference.project(|record| record as &dyn PendIdentity),
            ))
        } else {
            PendRef::retain_resident(original)
        }
    }

    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<NodeAccess<'a>, Error> {
        if self.pool.is_some() {
            let (state, ancestry) = held
                .access_pinned(|view| {
                    let record = view.downcast_ref::<Pend<Permit>>()?;
                    self.matches(record, generation)
                        .then_some((&record.node.state, &record.node.ancestry))
                })
                .ok_or(Error::Protection)?;
            Ok(NodeAccess::pooled(ancestry, state))
        } else {
            let slot = held.access(&self.state).ok_or(Error::Protection)?;
            slot.node_access(generation)
        }
    }

    fn is_shut(&'static self, generation: Generation) -> Result<bool, Error> {
        self.inspect_node(generation, |node| Ok(node.check_open().is_err()))
    }

    fn ancestry(
        &'static self,
        generation: Generation,
        probe: Probe,
    ) -> Result<AncestryLocator, Error> {
        if let Probe::Grant { require_holding } = probe {
            self.inspect_node(generation, |node| {
                node.check_open()?;
                if require_holding && node.holding_count() == 0 {
                    return Err(Error::Exhausted);
                }
                Ok(())
            })?;
        }
        // Ancestry cannot change in the lifetime of this generation.
        self.state
            .acquire(|slot| Ok(slot.pend(generation)?.node.ancestry.topology()))?
    }

    fn references(&self) -> &AtomicUsize {
        assert!(
            self.pool.is_none(),
            "only resident records use this account"
        );
        &self.references
    }

    fn observe(&'static self, generation: Generation) -> Result<RecordObservation, Error> {
        self.inspect_node(generation, |node| {
            Ok(RecordObservation {
                holdings: node.holding_count(),
                revoked: node.check_open() == Err(Error::Revoked),
            })
        })
    }

    fn permit_type(&self) -> TypeId {
        TypeId::of::<Permit>()
    }

    fn authority<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a dyn Any, Error> {
        if self.pool.is_some() {
            let (state, permit) = held
                .access_pinned(|view| {
                    let record = view.downcast_ref::<Pend<Permit>>()?;
                    self.matches(record, generation)
                        .then_some((&record.node.state, &record.permit))
                })
                .ok_or(Error::Protection)?;
            if state.holding_count() == 0 {
                return Err(Error::Exhausted);
            }
            Ok(permit)
        } else {
            let slot = held.access(&self.state).ok_or(Error::Protection)?;
            if slot.node_access(generation)?.holding_count() == 0 {
                return Err(Error::Exhausted);
            }
            Ok(&slot.pend(generation)?.permit)
        }
    }
}

impl<Permit: Copy + Send + Sync, Placement: Send + 'static> RecordStorage<Permit, Placement> {
    fn matches(&self, record: &Pend<Permit>, generation: Generation) -> bool {
        record.locator.id()
            == PendId {
                position: ptr::from_ref(self).addr(),
                generation,
            }
    }

    fn inspect_node<R>(
        &'static self,
        generation: Generation,
        inspect: impl FnOnce(&NodeAccess<'_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        if self.pool.is_some() {
            let mut work = TurnWorkspace::<1>::new();
            let mut pins = [const { None }; 1];
            let mut plan = work.plan_with_pins(&mut pins);
            PendStorage::plan(self, generation, &mut plan)?;
            plan.acquire(TurnMode::Fast, |held| {
                inspect(&self.branch(held, generation)?)
            })?
        } else {
            self.state
                .acquire(|slot| inspect(&slot.node_access(generation)?))?
        }
    }
}

pub(super) trait DirectPosition {
    fn position(&mut self) -> &mut HoldingPosition;
}

impl DirectPosition for HoldingPosition {
    fn position(&mut self) -> &mut HoldingPosition {
        self
    }
}

impl<Permit: Copy + Send, Placement: DirectPosition + Send + 'static> HoldingOwner
    for RecordStorage<Permit, Placement>
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        RecordStorage::plan(self, plan);
    }

    fn check_distribution(
        &'static self,
        _held: &mut TurnAccess<'_>,
        _epoch: Option<Generation>,
    ) -> Result<(), Error> {
        // A direct position has no enclosing namespace admission.
        Ok(())
    }

    fn inspect<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a HoldingPosition, Error> {
        Ok(self.protected_position(held, epoch, index)?)
    }

    fn withdraw(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
    ) -> Result<HeldPend, Error> {
        self.protected_position(held, epoch, index)?
            .withdraw(generation)
    }

    fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        holding: HeldPend,
    ) {
        self.protected_position(held, epoch, index)
            .expect("protected receive position")
            .accept(generation, holding)
    }
}

impl<Permit: Copy + Send, Placement: Send + 'static> RecordStorage<Permit, Placement> {
    fn protected_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error>
    where
        Placement: DirectPosition,
    {
        assert_eq!((epoch, index), (None, 0));
        Ok(held
            .access(&self.state)
            .ok_or(Error::Protection)?
            .placement
            .position())
    }
}

enum Ledger<Permit: 'static> {
    Resident(Option<Pend<Permit>>),
    Pooled(Option<StableOwner<'static, 'static, Pend<Permit>>>),
    Returning(Detached<'static, 'static, Pend<Permit>>),
}

impl<Permit> Ledger<Permit> {
    fn get(&self) -> Option<&Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_ref(),
            Self::Pooled(record) => record.as_ref().map(StableOwner::get),
            Self::Returning(_) => None,
        }
    }

    fn returning(&self) -> Option<&Pend<Permit>> {
        match self {
            Self::Returning(record) => Some(record.get()),
            _ => None,
        }
    }
}

pub(super) struct Slot<Permit: 'static, Placement> {
    pub(super) placement: Placement,
    generation: Option<Generation>,
    ledger: Ledger<Permit>,
    resident_edges: Option<ResidentEdges>,
}

impl<Permit: Copy, Placement> Slot<Permit, Placement> {
    pub(super) fn origin(&self) -> Option<super::RootRef> {
        self.ledger.get()?.node.ancestry.origin()
    }

    #[cfg(test)]
    pub(super) fn node(&mut self) -> Option<NodeAccess<'_>> {
        self.node_access(self.generation?).ok()
    }

    fn pend(&self, generation: Generation) -> Result<&Pend<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.ledger.get().ok_or(Error::Receiver)
    }

    #[cfg(test)]
    pub(super) fn current_node_access(&mut self) -> Result<NodeAccess<'_>, Error> {
        self.node_access(self.generation.ok_or(Error::Receiver)?)
    }

    pub(super) fn node_access(&mut self, generation: Generation) -> Result<NodeAccess<'_>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        let Ledger::Resident(Some(record)) = &mut self.ledger else {
            return Err(Error::Receiver);
        };
        Ok(NodeAccess::resident(
            &mut record.node,
            self.resident_edges.as_mut(),
        ))
    }

    // Keep the resident construction's large value temporary out of the
    // pooled publication frame.
    #[inline(never)]
    fn install_resident(&mut self, locator: PendLocator, permit: &Permit, ancestry: Ancestry) {
        let Ledger::Resident(record) = &mut self.ledger else {
            unreachable!("original resident ledger");
        };
        *record = Some(Pend::new(locator, permit, ancestry));
    }

    fn ready_to_reclaim(&mut self, generation: Generation, references: usize) -> Result<(), Error> {
        let node = self.node_access(generation)?;
        if node.holding_count() != 0 {
            return Err(Error::Installed);
        }
        if references != 0 || !node.can_reclaim() {
            return Err(Error::References);
        }
        Ok(())
    }

    fn next_record(&mut self, references: usize) -> Result<Generation, Error> {
        match &self.ledger {
            Ledger::Pooled(Some(_)) | Ledger::Returning(_) => return Err(Error::Installed),
            Ledger::Resident(Some(_)) => {
                let generation = self.generation.expect("published resident");
                self.ready_to_reclaim(generation, references)?;
                let node = self.node_access(generation)?;
                if node.parent().is_some() || node.origin().is_some() {
                    return Err(Error::References);
                }
            }
            _ => {}
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }
}

/// Generation and placement storage. A supplied pool owns the complete
/// typed Pend, including its ancestry, holdings and revocation indices.
pub struct RecordStorage<Permit: 'static, Placement: 'static> {
    state: TurnLock<Slot<Permit, Placement>>,
    references: AtomicUsize,
    pool: Option<&'static Pool<'static, Stable<Pend<Permit>>>>,
    edges: Option<&'static Pool<'static, EdgeMaterial>>,
}

/// Supply a branch record independently of the receiver that will install it.
pub type RecordSlot<Permit> = RecordStorage<Permit, ()>;

/// Co-locate a supplied record and a direct receiving position in one Turn.
/// The record and the receiver have independent generations and lifecycles.
pub type DirectSlot<Permit> = RecordStorage<Permit, HoldingPosition>;

impl<Permit: Copy> DirectSlot<Permit> {
    pub const fn new() -> Self {
        Self::resident(HoldingPosition::EMPTY)
    }

    /// Supply actual relationship edges for this record and its descendants.
    pub const fn with_edges(pool: &'static Pool<'static, EdgeMaterial>) -> Self {
        Self::resident_with_edges(HoldingPosition::EMPTY, Some(pool))
    }

    pub const fn with_pool(
        pool: &'static Pool<'static, Stable<Pend<Permit>>>,
        edges: &'static Pool<'static, EdgeMaterial>,
    ) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled(HoldingPosition::EMPTY, pool, edges)
    }
}

impl<Permit: Copy> RecordSlot<Permit> {
    pub const fn new() -> Self {
        Self::resident(())
    }

    /// Supply actual relationship edges independently of the receiver.
    pub const fn with_edges(pool: &'static Pool<'static, EdgeMaterial>) -> Self {
        Self::resident_with_edges((), Some(pool))
    }

    pub const fn with_pool(
        pool: &'static Pool<'static, Stable<Pend<Permit>>>,
        edges: &'static Pool<'static, EdgeMaterial>,
    ) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled((), pool, edges)
    }
}

impl<Permit: Copy, Placement: Send + 'static> RecordStorage<Permit, Placement> {
    pub(in crate::basis) const fn resident(placement: Placement) -> Self {
        Self::resident_with_edges(placement, None)
    }

    const fn resident_with_edges(
        placement: Placement,
        edges: Option<&'static Pool<'static, EdgeMaterial>>,
    ) -> Self {
        Self {
            state: TurnLock::new(Slot {
                placement,
                generation: None,
                ledger: Ledger::Resident(None),
                resident_edges: if edges.is_none() {
                    Some(ResidentEdges::new())
                } else {
                    None
                },
            }),
            references: AtomicUsize::new(0),
            pool: None,
            edges,
        }
    }

    const fn pooled(
        placement: Placement,
        pool: &'static Pool<'static, Stable<Pend<Permit>>>,
        edges: &'static Pool<'static, EdgeMaterial>,
    ) -> Self
    where
        Permit: Send + Sync,
    {
        Self {
            state: TurnLock::new(Slot {
                placement,
                generation: None,
                ledger: Ledger::Pooled(None),
                resident_edges: None,
            }),
            references: AtomicUsize::new(0),
            pool: Some(pool),
            edges: Some(edges),
        }
    }

    pub(crate) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
        if let Some(pool) = self.pool {
            let _ = pool.plan(plan);
        }
        // Root publication allocates no edge. Derive includes the actual
        // parent supply through its source authorization plan.
    }

    pub(super) fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>> {
        self.edges
    }

    pub(super) fn state(&self) -> &TurnLock<Slot<Permit, Placement>> {
        &self.state
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        // On overflow, Turn fails acquisition before running the commit.
        let _ = plan.insert(&self.state);
    }

    pub(super) fn publish_record(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
        ancestry: Ancestry,
    ) -> Result<PendRef, Error>
    where
        Permit: Send + Sync,
    {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        let generation = slot.next_record(self.references.load(Ordering::Acquire))?;
        let locator = PendLocator {
            storage: self,
            generation,
            depth: ancestry.depth(),
        };
        let reference = if let Some(pool) = self.pool {
            self.install_pooled(held, pool, locator, &permit, ancestry)?
        } else {
            slot.install_resident(locator, &permit, ancestry);
            PendRef::published_resident(locator)
        };
        held.access(&self.state)
            .expect("protected record")
            .generation = Some(generation);
        Ok(reference)
    }

    // Separate the by-value Pool initializer and its error value from
    // resident publication; neither alternative retains the other's temporaries.
    #[inline(never)]
    fn install_pooled(
        &'static self,
        held: &mut TurnAccess<'_>,
        pool: &'static Pool<'static, Stable<Pend<Permit>>>,
        locator: PendLocator,
        permit: &Permit,
        ancestry: Ancestry,
    ) -> Result<PendRef, Error>
    where
        Permit: Send + Sync,
    {
        let (_, reference) = pool
            .occupy_stable_held(
                held,
                &self.state,
                |slot| {
                    let Ledger::Pooled(record) = &mut slot.ledger else {
                        unreachable!("original pooled ledger");
                    };
                    record
                },
                Stable::with_turn(Pend::new(locator, permit, ancestry)),
            )
            .map_err(|(_, error)| Error::Pool(error))?;
        Ok(PendRef::Pooled(
            reference.project(|record| record as &dyn PendIdentity),
        ))
    }

    /// Reclaim the supplied record. A co-located receiver can be serving a
    /// different branch. An exhausted leaf may still need to detach its edge
    /// when ordinary retirement beats the parent's revocation sweep.
    pub fn reclaim(&'static self, original: PendId, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        if original.position != ptr::from_ref(self).addr() {
            return Err(Error::Receiver);
        }
        let generation = original.generation;
        if self.pool.is_some() {
            return self.reclaim_pooled(generation, mode);
        }
        let parent = self.state.acquire(|state| {
            state.ready_to_reclaim(generation, self.references.load(Ordering::Acquire))?;
            Ok::<_, Error>(state.node_access(generation)?.parent())
        })??;
        self.reclaim_generation(generation, parent, mode)
    }

    /// Rediscover a published root in its supplier's own position.
    pub(in crate::basis) fn reclaim_origin_root(&'static self, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        let original = self.state.acquire(|slot| {
            let record = slot
                .ledger
                .get()
                .or_else(|| slot.ledger.returning())
                .ok_or(Error::Receiver)?;
            if record.node.ancestry.origin().is_none() {
                return Err(Error::Receiver);
            }
            Ok::<_, Error>(record.locator.id())
        })??;
        self.reclaim(original, mode)
    }

    /// Settle a prepaid resident root under its enclosing object's Turn.
    pub(in crate::basis) fn reclaim_resident_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        original: PendId,
    ) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        if self.pool.is_some() || original.position != ptr::from_ref(self).addr() {
            return Err(Error::Receiver);
        }
        self.reclaim_locked(held, original.generation, None)
    }

    /// Recover one child record after its revocation edge has detached.
    ///
    /// The supplier retains this anchor in its own inventory. The current
    /// generation and immutable parent in the anchor identify the obligation
    /// without a caller's PendId or Sweep. Slots without a detached child
    /// return false. A successful return of true reclaims the selected
    /// generation, including its ledger in the original Pool if supplied
    /// there. Live holdings, references, descendants, or a busy Turn leave
    /// the obligation in place. A concurrent return of that generation
    /// after selection yields Error::Receiver.
    pub fn advance_child_reclamation(&'static self, mode: TurnMode) -> Result<bool, Error>
    where
        Permit: Send + Sync,
    {
        let pending = self.state.acquire(|slot| {
            if let Some(record) = slot.ledger.returning() {
                return Ok::<_, Error>(
                    record
                        .node
                        .ancestry
                        .parent()
                        .map(|_| (record.locator, true)),
                );
            }
            Ok(slot.ledger.get().map(|record| (record.locator, false)))
        })??;
        let Some((original, returning)) = pending else {
            return Ok(false);
        };
        if !returning
            && !self.inspect_node(original.generation, |node| {
                Ok(node.detached_parent().is_some())
            })?
        {
            return Ok(false);
        }
        self.reclaim(original.id(), mode)?;
        Ok(true)
    }

    fn reclaim_generation(
        &'static self,
        generation: Generation,
        parent: Option<PendLocator>,
        mode: TurnMode,
    ) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        // Original record, its optional typed pool, and either the Root or
        // the original parent with its optional edge pool.
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        if let AncestryLocator::Origin(origin) = self.ancestry(generation, Probe::Topology)? {
            origin.plan(&mut plan);
        }
        if let Some(parent) = parent {
            parent.plan(&mut plan)?;
            parent.plan_edges(&mut plan);
        }
        plan.acquire(mode, |held| self.reclaim_locked(held, generation, parent))?
    }

    fn reclaim_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        parent: Option<PendLocator>,
    ) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        let state = held.access(&self.state).ok_or(Error::Protection)?;
        state.ready_to_reclaim(generation, self.references.load(Ordering::Acquire))?;
        let target = state.pend(generation)?.locator;
        let node = state.node_access(generation)?;
        if node.parent() != parent {
            return Err(Error::Receiver);
        }
        let origin = node.origin();
        let parent = node.retirement_parent();
        if let Some(origin) = origin {
            origin.check_reclaim(held)?;
        }
        if let Some(parent) = parent {
            parent.check_reclaim(held, target)?;
        }

        let slot = held.access(&self.state).expect("original protected record");
        match &mut slot.ledger {
            Ledger::Resident(record) => *record = None,
            _ => return Err(Error::Receiver),
        }
        if let Some(parent) = parent {
            parent.finish_reclaim(held, target);
        }
        if let Some(origin) = origin {
            origin.release_root(held, target);
        }
        Ok(())
    }

    // The original supplier retains base ownership and the durable return
    // obligation. The actual pooled Node and its reference head are not
    // accessed mutably through that supplier.
    fn reclaim_pooled(&'static self, generation: Generation, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        let pool = self.pool.expect("original typed supply");
        let pending = self.state.acquire(|slot| {
            if slot.generation != Some(generation) {
                return Err(Error::Receiver);
            }
            match &slot.ledger {
                Ledger::Returning(_) => Ok(None),
                Ledger::Pooled(Some(owner)) => {
                    let record = owner.get();
                    Ok(Some((
                        record.locator,
                        record.node.ancestry.parent(),
                        record.node.ancestry.origin(),
                    )))
                }
                _ => Err(Error::Receiver),
            }
        })??;
        if let Some((target, parent, origin)) = pending {
            let mut work = TurnWorkspace::<5>::new();
            let mut pins = [const { None }; 2];
            let mut plan = work.plan_with_pins(&mut pins);
            self.plan(&mut plan);
            let _ = pool.plan(&mut plan);
            target.plan(&mut plan)?;
            if let Some(parent) = parent {
                parent.plan(&mut plan)?;
                parent.plan_edges(&mut plan);
            }
            if let Some(origin) = origin {
                origin.plan(&mut plan);
            }
            plan.acquire(mode, |held| {
                let node = target.get(held)?;
                if node.holding_count() != 0 {
                    return Err(Error::Installed);
                }
                if !node.can_reclaim() {
                    return Err(Error::References);
                }
                if node.parent() != parent || node.origin() != origin {
                    return Err(Error::Receiver);
                }
                let parent = node.retirement_parent();
                if let Some(parent) = parent {
                    parent.check_reclaim(held, target)?;
                }
                if let Some(origin) = origin {
                    origin.check_reclaim(held)?;
                }
                // Exclude all new lookup before checking ordinary references.
                pool.check_slots_held(held, 0).map_err(Error::Pool)?;
                let slot = held.access(&self.state).ok_or(Error::Protection)?;
                if slot.generation != Some(generation) {
                    return Err(Error::Receiver);
                }
                let Ledger::Pooled(Some(owner)) = &slot.ledger else {
                    return Err(Error::Receiver);
                };
                if owner.ordinary_references() != 1 {
                    return Err(Error::References);
                }
                let Ledger::Pooled(owner) = &mut slot.ledger else {
                    unreachable!()
                };
                slot.ledger = Ledger::Returning(owner.take().expect("original base").detach());
                if let Some(parent) = parent {
                    parent.finish_reclaim(held, target);
                }
                if let Some(origin) = origin {
                    origin.release_root(held, target);
                }
                Ok(())
            })??;
        }
        self.return_pooled(generation, mode)
    }

    // The Node's actual Turn and its plan pin have both ended. Only now
    // may the original detached allocation be returned and destroyed.
    #[inline(never)]
    fn return_pooled(&'static self, generation: Generation, mode: TurnMode) -> Result<(), Error> {
        let pool = self.pool.expect("original typed supply");
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        let record = plan.acquire(mode, |held| {
            let slot = held.access(&self.state).ok_or(Error::Protection)?;
            if slot.generation != Some(generation) || !matches!(slot.ledger, Ledger::Returning(_)) {
                return Err(Error::Receiver);
            }
            let Ledger::Returning(owner) =
                core::mem::replace(&mut slot.ledger, Ledger::Pooled(None))
            else {
                unreachable!()
            };
            match owner.take_held(held) {
                Ok(record) => Ok(record),
                Err((owner, error)) => {
                    held.access(&self.state).expect("original supplier").ledger =
                        Ledger::Returning(owner);
                    Err(Error::Pool(error))
                }
            }
        })??;
        drop(record);
        Ok(())
    }
}

impl<Permit: Copy + Send + Sync, Issuer: Send> RecordStorage<Permit, Issuer> {
    /// The founding issuer's optional receipt lives under its original record Turn.
    pub(in crate::basis) fn issuer<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
    ) -> &'a mut Issuer {
        &mut held
            .access(&self.state)
            .expect("original founding record")
            .placement
    }

    /// Preflight the precise next generation of a prepaid resident founding
    /// record. A pooled record would still need a fallible allocation.
    pub(in crate::basis) fn resident_root_generation(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Generation, Error> {
        if self.pool.is_some() {
            return Err(Error::Protection);
        }
        held.access(&self.state)
            .ok_or(Error::Protection)?
            .next_record(self.references.load(Ordering::Acquire))
    }

    pub(in crate::basis) fn issue_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: super::holding::PreparedPosition,
        permit: Permit,
        origin: Option<super::RootRef>,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let ancestry = origin.map_or(Ancestry::Private, Ancestry::Origin);
        let reference = self.publish_record(held, permit, ancestry)?;
        let root = reference.locator();
        let holding = receiver.install(held, HeldPend(reference));
        Ok((holding, BranchRevoker::issued(root)))
    }
}

impl<Permit: Copy> DirectSlot<Permit> {
    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error>
    where
        Permit: Send + Sync,
    {
        let receiver = PositionRef::new(self, None, 0).prepare(held)?;
        self.issue_root(held, receiver, permit, None)
    }

    /// Construct the exact Root relationship before the new Pend is visible.
    pub(in crate::basis) fn publish_origin(
        &'static self,
        held: &mut TurnAccess<'_>,
        origin: super::RootRef,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error>
    where
        Permit: Send + Sync,
    {
        let receiver = PositionRef::new(self, None, 0).prepare(held)?;
        self.issue_root(held, receiver, permit, Some(origin))
    }

    pub(crate) fn derive(
        &'static self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Permit>,
        narrowed: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error>
    where
        Permit: Send + Sync,
    {
        let destination = PositionRef::new(self, None, 0).prepare(held)?;
        branch::derive(source, held, self, destination, narrowed)
    }
}

impl<Permit: Copy> Default for RecordSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Permit: Copy> Default for DirectSlot<Permit> {
    fn default() -> Self {
        Self::new()
    }
}

impl<Permit: Copy + Send + Sync, Placement: Send + 'static> RecordStorage<Permit, Placement> {
    /// Recover only an already closed branch.
    pub fn resume_revocation(&'static self) -> Result<Option<Sweep>, Error> {
        let original = self
            .state
            .acquire(|slot| slot.ledger.get().map(|record| record.locator))?;
        let Some(original) = original else {
            return Ok(None);
        };
        if self.is_shut(original.generation)? {
            Ok(Some(Sweep(original)))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/record.rs"]
mod tests;
