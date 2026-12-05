//! Typed ledgers, permanent record anchors, and their supply and return.

use core::any::TypeId;
use core::{
    any::Any,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::memory::allocator::treaty::pool::{Occupied, Pool};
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
    node: Node,
    permit: Permit,
}

impl<Permit: Copy> Pend<Permit> {
    fn new(permit: &Permit, ancestry: Ancestry) -> Self {
        Self {
            node: Node::new(ancestry),
            permit: *permit,
        }
    }

    pub(super) fn is_held(&self) -> bool {
        self.node.holding_count() != 0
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

    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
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
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<NodeAccess<'a>, Error>;
    fn is_shut(&self, generation: Generation) -> Result<bool, Error>;
    fn ancestry(&self, generation: Generation, probe: Probe) -> Result<AncestryLocator, Error>;
    fn references(&self) -> &AtomicUsize;
    fn observe(&self, generation: Generation) -> Result<RecordObservation, Error>;
    fn permit_type(&self) -> TypeId;
    fn authority<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a dyn Any, Error>;
}

impl<Permit: Copy + Send, Placement: Send + 'static> PendStorage
    for RecordStorage<Permit, Placement>
{
    fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>> {
        self.edges
    }

    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        RecordStorage::plan(self, plan);
    }

    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<NodeAccess<'a>, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        slot.node_access(generation)
    }

    fn is_shut(&self, generation: Generation) -> Result<bool, Error> {
        self.state
            .acquire(|slot| Ok(slot.pend(generation)?.node.check_open().is_err()))?
    }

    fn ancestry(&self, generation: Generation, probe: Probe) -> Result<AncestryLocator, Error> {
        self.state.acquire(|slot| {
            let ledger = slot.pend(generation)?;
            if let Probe::Grant { require_holding } = probe {
                ledger.node.check_open()?;
                if require_holding && !ledger.is_held() {
                    return Err(Error::Exhausted);
                }
            }
            Ok(ledger.node.ancestry())
        })?
    }

    fn references(&self) -> &AtomicUsize {
        &self.references
    }

    fn observe(&self, generation: Generation) -> Result<RecordObservation, Error> {
        self.state.acquire(|slot| {
            let node = &slot.pend(generation)?.node;
            Ok(RecordObservation {
                holdings: node.holding_count(),
                revoked: node.check_open() == Err(Error::Revoked),
            })
        })?
    }

    fn permit_type(&self) -> TypeId {
        TypeId::of::<Permit>()
    }

    fn authority<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a dyn Any, Error> {
        let record = held
            .access(&self.state)
            .ok_or(Error::Protection)?
            .pend(generation)?;
        if !record.is_held() {
            return Err(Error::Exhausted);
        }
        Ok(&record.permit)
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
    Pooled(Option<Occupied<'static, 'static, Pend<Permit>>>),
}

impl<Permit> Ledger<Permit> {
    fn get(&self) -> Option<&Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_ref(),
            Self::Pooled(record) => record.as_ref().map(Occupied::get),
        }
    }

    fn get_mut(&mut self) -> Option<&mut Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_mut(),
            Self::Pooled(record) => record.as_mut().map(Occupied::get_mut),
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
    pub(super) fn node(&self) -> Option<&Node> {
        self.ledger.get().map(|record| &record.node)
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
        let node = &mut self.ledger.get_mut().ok_or(Error::Receiver)?.node;
        Ok(NodeAccess::new(node, self.resident_edges.as_mut()))
    }

    // Keep the resident construction's large value temporary out of the
    // pooled publication frame. In particular a Copy delivery must not pay
    // for both mutually exclusive constructions on its dispatcher stack.
    #[inline(never)]
    fn install_resident(&mut self, permit: &Permit, ancestry: Ancestry) {
        let Ledger::Resident(record) = &mut self.ledger else {
            unreachable!("original resident ledger");
        };
        *record = Some(Pend::new(permit, ancestry));
    }

    fn ready_to_reclaim(&self, generation: Generation, references: usize) -> Result<(), Error> {
        let node = &self.pend(generation)?.node;
        if node.holding_count() != 0 {
            return Err(Error::Installed);
        }
        if references != 0 || !node.can_reclaim() {
            return Err(Error::References);
        }
        Ok(())
    }

    fn next_record(&self, references: usize) -> Result<Generation, Error> {
        if let Some(generation) = self.generation {
            if let Some(node) = self.node() {
                self.ready_to_reclaim(generation, references)?;
                if matches!(self.ledger, Ledger::Pooled(_)) {
                    return Err(Error::Installed);
                }
                if node.parent().is_some() || node.origin().is_some() {
                    return Err(Error::References);
                }
            }
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }
}

/// Generation and placement storage. A supplied pool owns the complete
/// typed Pend, including its ancestry, holdings and revocation indices.
pub struct RecordStorage<Permit: 'static, Placement: 'static> {
    state: TurnLock<Slot<Permit, Placement>>,
    references: AtomicUsize,
    pool: Option<&'static Pool<'static, Pend<Permit>>>,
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
        pool: &'static Pool<'static, Pend<Permit>>,
        edges: Option<&'static Pool<'static, EdgeMaterial>>,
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
        pool: &'static Pool<'static, Pend<Permit>>,
        edges: Option<&'static Pool<'static, EdgeMaterial>>,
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
        pool: &'static Pool<'static, Pend<Permit>>,
        edges: Option<&'static Pool<'static, EdgeMaterial>>,
    ) -> Self
    where
        Permit: Send + Sync,
    {
        Self {
            state: TurnLock::new(Slot {
                placement,
                generation: None,
                ledger: Ledger::Pooled(None),
                resident_edges: if edges.is_none() {
                    Some(ResidentEdges::new())
                } else {
                    None
                },
            }),
            references: AtomicUsize::new(0),
            pool: Some(pool),
            edges,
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
        Permit: Send,
    {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        let generation = slot.next_record(self.references.load(Ordering::Acquire))?;
        if let Some(pool) = self.pool {
            self.install_pooled(held, pool, &permit, ancestry)?;
        } else {
            slot.install_resident(&permit, ancestry);
        }
        let slot = held.access(&self.state).expect("protected record");
        slot.generation = Some(generation);
        Ok(PendRef::published(PendLocator {
            storage: self,
            generation,
            depth: slot.node().expect("published Pend").depth(),
        }))
    }

    // Separate the by-value Pool initializer and its error value from
    // resident publication; neither alternative retains the other's temporaries.
    #[inline(never)]
    fn install_pooled(
        &'static self,
        held: &mut TurnAccess<'_>,
        pool: &'static Pool<'static, Pend<Permit>>,
        permit: &Permit,
        ancestry: Ancestry,
    ) -> Result<(), Error> {
        pool.occupy_held(
            held,
            &self.state,
            |slot| {
                let Ledger::Pooled(record) = &mut slot.ledger else {
                    unreachable!("original pooled ledger");
                };
                record
            },
            Pend::new(permit, ancestry),
        )
        .map_err(|(_, error)| Error::Pool(error))
    }

    /// Reclaim the supplied record. A co-located receiver can be serving a
    /// different branch. An exhausted leaf may still need to detach its edge
    /// when ordinary retirement beats the parent's revocation sweep.
    pub fn reclaim(&'static self, original: PendId, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send,
    {
        if original.position != ptr::from_ref(self).addr() {
            return Err(Error::Receiver);
        }
        let generation = original.generation;
        let parent = self.state.acquire(|state| {
            state.ready_to_reclaim(generation, self.references.load(Ordering::Acquire))?;
            Ok::<_, Error>(state.pend(generation)?.node.parent())
        })??;
        self.reclaim_generation(generation, parent, mode)
    }

    /// Rediscover a published root in its supplier's own position.
    pub(in crate::basis) fn reclaim_origin_root(&'static self, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send,
    {
        let generation = self.state.acquire(|slot| {
            if slot.node().and_then(Node::origin).is_none() {
                return Err(Error::Receiver);
            }
            slot.generation.ok_or(Error::Receiver)
        })??;
        self.reclaim_generation(generation, None, mode)
    }

    /// Settle a prepaid resident root under its enclosing object's Turn.
    pub(in crate::basis) fn reclaim_resident_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        original: PendId,
    ) -> Result<(), Error>
    where
        Permit: Send,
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
        Permit: Send,
    {
        let pending = self.state.acquire(|slot| {
            let Some(parent) = slot.node().and_then(Node::detached_parent) else {
                return Ok(None);
            };
            let generation = slot.generation.expect("detached child generation");
            slot.ready_to_reclaim(generation, self.references.load(Ordering::Acquire))?;
            Ok::<_, Error>(Some((generation, parent)))
        })??;
        let Some((generation, parent)) = pending else {
            return Ok(false);
        };
        self.reclaim_generation(generation, Some(parent), mode)?;
        Ok(true)
    }

    fn reclaim_generation(
        &'static self,
        generation: Generation,
        parent: Option<PendLocator>,
        mode: TurnMode,
    ) -> Result<(), Error>
    where
        Permit: Send,
    {
        // Original record, its optional typed pool, and either the Root or
        // the original parent with its optional edge pool.
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        if let AncestryLocator::Origin(origin) = self.ancestry(generation, Probe::Topology)? {
            origin.plan(&mut plan);
        }
        if let Some(pool) = self.pool {
            let _ = pool.plan(&mut plan);
        }
        if let Some(parent) = parent {
            parent.plan(&mut plan);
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
        Permit: Send,
    {
        let state = held.access(&self.state).ok_or(Error::Protection)?;
        state.ready_to_reclaim(generation, self.references.load(Ordering::Acquire))?;
        let node = &state.pend(generation)?.node;
        if node.parent() != parent {
            return Err(Error::Receiver);
        }
        let target = PendLocator {
            storage: self,
            generation,
            depth: node.depth(),
        };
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
            Ledger::Pooled(_) => self.return_pooled(held)?,
        }
        if let Some(parent) = parent {
            parent.finish_reclaim(held, target);
        }
        if let Some(origin) = origin {
            origin.release_root(held, target);
        }
        Ok(())
    }

    // A settled Pend has no remaining edges or external holdings. Its only
    // possible destructor is the bounded atomic return of its parent
    // reference. Keep the moved value out of the resident retirement frame.
    #[inline(never)]
    fn return_pooled(&'static self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let slot = held.access(&self.state).expect("protected pooled ledger");
        let Ledger::Pooled(record) = &mut slot.ledger else {
            unreachable!("original pooled ledger");
        };
        let original = record.take().expect("checked pooled ledger");
        match original.take_held(held) {
            Ok(record) => {
                drop(record);
                Ok(())
            }
            Err((original, error)) => {
                let slot = held.access(&self.state).expect("protected pooled ledger");
                let Ledger::Pooled(record) = &mut slot.ledger else {
                    unreachable!("original pooled ledger");
                };
                *record = Some(original);
                Err(Error::Pool(error))
            }
        }
    }
}

impl<Permit: Copy + Send, Issuer: Send> RecordStorage<Permit, Issuer> {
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
        Permit: Send,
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
        Permit: Send,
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
        Permit: Send,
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

impl<Permit: Copy + Send, Placement: Send + 'static> RecordStorage<Permit, Placement> {
    /// Recover only an already closed branch.
    pub fn resume_revocation(&'static self) -> Result<Option<Sweep>, Error> {
        self.state.acquire(|state| {
            let Some(generation) = state.generation else {
                return Ok(None);
            };
            let Some(node) = state.node() else {
                return Ok(None);
            };
            if node.check_open().is_ok() {
                return Ok(None);
            }
            Ok(Some(Sweep(PendLocator {
                storage: self,
                generation,
                depth: node.depth(),
            })))
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/record.rs"]
mod tests;
