//! Resident records, exact supply receipts, and receiving positions.

use core::any::TypeId;
use core::{
    any::Any,
    num::NonZeroU64,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::memory::allocator::treaty::pool::{Pool, StableKey, StablePhase};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    Error,
    branch::{Ancestry, AncestryLocator, EdgeMaterial, Node, NodeAccess, ResidentEdges},
    holding::{HoldingOwner, HoldingPosition},
    location::{PendId, PendLocator, PendPool, Probe, lookup_error, resident_sequence},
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
    pub(super) node: Node,
    pub(super) permit: Permit,
}

impl<Permit: Copy> Pend<Permit> {
    fn new(locator: PendLocator, permit: &Permit, ancestry: Ancestry) -> Self {
        Self {
            node: Node::new(locator, ancestry),
            permit: *permit,
        }
    }
}

/// A resident Pend can settle its holding without knowing the resource domain.
pub(super) trait ResidentStorage: Any + Sync {
    fn identity_scope(&self) -> usize;
    fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>>;
    fn plan(&'static self, sequence: NonZeroU64, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error>;
    fn origin_held(
        &'static self,
        held: &mut TurnAccess<'_>,
        sequence: NonZeroU64,
    ) -> Result<Option<super::RootRef>, Error>;
    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        sequence: NonZeroU64,
    ) -> Result<NodeAccess<'a>, Error>;
    fn ancestry(
        &'static self,
        sequence: NonZeroU64,
        probe: Probe,
    ) -> Result<AncestryLocator, Error>;
    fn references(&self) -> &AtomicUsize;
    fn observe_resident(&'static self, sequence: NonZeroU64) -> Result<RecordObservation, Error>;
    fn permit_type(&self) -> TypeId;
    fn authority<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        sequence: NonZeroU64,
    ) -> Result<&'a dyn Any, Error>;
}

impl<Permit: Copy + Send + Sync, Placement: Send + 'static> ResidentStorage
    for RecordStorage<Permit, Placement>
{
    fn identity_scope(&self) -> usize {
        self.pool.map_or(ptr::from_ref(self).addr(), |pool| {
            ptr::from_ref(pool.records).addr()
        })
    }

    fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>> {
        RecordStorage::edge_pool(self)
    }

    fn plan(
        &'static self,
        _sequence: NonZeroU64,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        RecordStorage::plan(self, plan);
        Ok(())
    }

    fn origin_held(
        &'static self,
        held: &mut TurnAccess<'_>,
        sequence: NonZeroU64,
    ) -> Result<Option<super::RootRef>, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        Ok(slot.pend(sequence)?.node.ancestry.origin())
    }

    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        sequence: NonZeroU64,
    ) -> Result<NodeAccess<'a>, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        slot.node_access(sequence)
    }

    fn ancestry(
        &'static self,
        sequence: NonZeroU64,
        probe: Probe,
    ) -> Result<AncestryLocator, Error> {
        self.state.acquire(|slot| {
            if let Probe::Grant { require_holding } = probe {
                let node = slot.node_access(sequence)?;
                node.check_open()?;
                if require_holding && node.holding_count() == 0 {
                    return Err(Error::Exhausted);
                }
            }
            Ok(slot.pend(sequence)?.node.ancestry.topology())
        })?
    }

    fn references(&self) -> &AtomicUsize {
        assert!(
            self.pool.is_none(),
            "only resident records use this account"
        );
        &self.references
    }

    fn observe_resident(&'static self, sequence: NonZeroU64) -> Result<RecordObservation, Error> {
        self.state.acquire(|slot| {
            let node = slot.node_access(sequence)?;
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
        sequence: NonZeroU64,
    ) -> Result<&'a dyn Any, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        if slot.node_access(sequence)?.holding_count() == 0 {
            return Err(Error::Exhausted);
        }
        Ok(&slot.pend(sequence)?.permit)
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
    // Only the exact publication receipt remains here. The original Pool
    // owns both the base retention and every unfinished storage return.
    Pooled(Option<StableKey<'static>>),
}

impl<Permit> Ledger<Permit> {
    fn get(&self) -> Option<&Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_ref(),
            Self::Pooled(_) => None,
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
        self.node_access(resident_sequence(self.generation?)).ok()
    }

    fn pend(&self, sequence: NonZeroU64) -> Result<&Pend<Permit>, Error> {
        self.ledger
            .get()
            .filter(|record| record.node.locator.sequence() == sequence)
            .ok_or(Error::Receiver)
    }

    #[cfg(test)]
    pub(super) fn current_node_access(&mut self) -> Result<NodeAccess<'_>, Error> {
        self.node_access(resident_sequence(self.generation.ok_or(Error::Receiver)?))
    }

    pub(super) fn node_access(&mut self, sequence: NonZeroU64) -> Result<NodeAccess<'_>, Error> {
        let Ledger::Resident(Some(record)) = &mut self.ledger else {
            return Err(Error::Receiver);
        };
        if record.node.locator.sequence() != sequence {
            return Err(Error::Receiver);
        }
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

    fn ready_to_reclaim(&mut self, sequence: NonZeroU64, references: usize) -> Result<(), Error> {
        let node = self.node_access(sequence)?;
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
            Ledger::Pooled(_) => return Err(Error::Protection),
            Ledger::Resident(Some(_)) => {
                let sequence = resident_sequence(self.generation.expect("published resident"));
                self.ready_to_reclaim(sequence, references)?;
                let node = self.node_access(sequence)?;
                if node.parent().is_some() || node.origin().is_some() {
                    return Err(Error::References);
                }
            }
            _ => {}
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }
}

/// Resident record or exact issue receipt, together with its separately
/// qualified receiving position. A supplied Pool owns the pooled record.
pub struct RecordStorage<Permit: 'static, Placement: 'static> {
    state: TurnLock<Slot<Permit, Placement>>,
    references: AtomicUsize,
    pool: Option<&'static PendPool<Permit>>,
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

    pub const fn with_pool(pool: &'static PendPool<Permit>) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled(HoldingPosition::EMPTY, pool)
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

    pub const fn with_pool(pool: &'static PendPool<Permit>) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled((), pool)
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

    const fn pooled(placement: Placement, pool: &'static PendPool<Permit>) -> Self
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
            edges: None,
        }
    }

    pub(crate) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
        if let Some(pool) = self.pool {
            let _ = pool.records.plan(plan);
        }
        // Root publication allocates no edge. Derive includes the actual
        // parent supply through its source authorization plan.
    }

    pub(super) fn edge_pool(&self) -> Option<&'static Pool<'static, EdgeMaterial>> {
        self.pool.map(|pool| pool.scope.edge_pool()).or(self.edges)
    }

    pub(super) fn supplies(
        &'static self,
        held: &mut TurnAccess<'_>,
        original: PendLocator,
    ) -> Result<bool, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        Ok(match &slot.ledger {
            Ledger::Resident(record) => record
                .as_ref()
                .is_some_and(|record| record.node.locator == original),
            Ledger::Pooled(key) => key.is_some_and(|key| {
                let pool = self.pool.expect("original typed supply");
                PendLocator::pooled(&pool.scope, key) == original
            }),
        })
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
        if let Some(pool) = self.pool {
            if !matches!(slot.ledger, Ledger::Pooled(None)) {
                return Err(Error::Installed);
            }
            return self.install_pooled(held, pool, &permit, ancestry);
        }
        let generation = slot.next_record(self.references.load(Ordering::Acquire))?;
        let locator = PendLocator::resident(self, generation);
        slot.install_resident(locator, &permit, ancestry);
        slot.generation = Some(generation);
        Ok(PendRef::published_resident(locator))
    }

    // Separate the by-value Pool initializer and its error value from
    // resident publication; neither alternative retains the other's temporaries.
    #[inline(never)]
    fn install_pooled(
        &'static self,
        held: &mut TurnAccess<'_>,
        pool: &'static PendPool<Permit>,
        permit: &Permit,
        ancestry: Ancestry,
    ) -> Result<PendRef, Error>
    where
        Permit: Send + Sync,
    {
        let (locator, reference) = pool
            .records
            .occupy_managed_held(held, ancestry, |ancestry, key| {
                let locator = PendLocator::pooled(&pool.scope, key);
                Pend::new(locator, permit, ancestry)
            })
            .map_err(|(_, error)| Error::Pool(error))?;
        let slot = held.access(&self.state).expect("original supply position");
        let Ledger::Pooled(receipt) = &mut slot.ledger else {
            unreachable!("original pooled ledger");
        };
        assert!(receipt.replace(locator.key()).is_none());
        Ok(PendRef::Pooled(reference.project(|record| &record.node)))
    }

    /// Reclaim the supplied record. A co-located receiver can be serving a
    /// different branch. An exhausted leaf may still need to detach its edge
    /// when ordinary retirement beats the parent's revocation sweep.
    pub fn reclaim(&'static self, original: PendId, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        if original.scope != self.identity_scope() {
            return Err(Error::Receiver);
        }
        let sequence = original.sequence;
        if self.pool.is_some() {
            return self.reclaim_pooled(sequence, mode);
        }
        let parent = self.state.acquire(|state| {
            state.ready_to_reclaim(sequence, self.references.load(Ordering::Acquire))?;
            Ok::<_, Error>(state.node_access(sequence)?.parent())
        })??;
        self.reclaim_resident(sequence, parent, mode)
    }

    /// Rediscover a published root in its supplier's own position.
    pub(in crate::basis) fn reclaim_origin_root(&'static self, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        if let Some(pool) = self.pool {
            let key = self.pooled_receipt()?.ok_or(Error::Receiver)?;
            let origin = pool
                .records
                .inspect_managed(key, |record, _| record.node.ancestry.origin())
                .map_err(lookup_error)?;
            if origin.is_none() {
                return Err(Error::Receiver);
            }
            return self.reclaim(PendLocator::pooled(&pool.scope, key).id(), mode);
        }
        let original = self.state.acquire(|slot| {
            let record = slot.ledger.get().ok_or(Error::Receiver)?;
            if record.node.ancestry.origin().is_none() {
                return Err(Error::Receiver);
            }
            Ok::<_, Error>(record.node.locator.id())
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
        if self.pool.is_some() || original.scope != self.identity_scope() {
            return Err(Error::Receiver);
        }
        self.reclaim_locked(held, original.sequence, None)
    }

    /// Recover one child record after its revocation edge has detached.
    ///
    /// The supplier's inventory retains the issue receipt. The actual
    /// publication and immutable parent identify the original obligation
    /// without a caller's PendId or Sweep. Slots without a detached child
    /// return false. A successful return of true reclaims the selected
    /// instance. Live holdings, references, descendants, or a busy Turn
    /// leave the obligation in place. A concurrent return of that instance
    /// after selection yields Error::Receiver.
    pub fn advance_child_reclamation(&'static self, mode: TurnMode) -> Result<bool, Error>
    where
        Permit: Send + Sync,
    {
        if let Some(pool) = self.pool {
            let Some(key) = self.pooled_receipt()? else {
                return Ok(false);
            };
            let (parent, phase) = pool
                .records
                .inspect_managed(key, |record, phase| (record.node.ancestry.parent(), phase))
                .map_err(lookup_error)?;
            let original = PendLocator::pooled(&pool.scope, key);
            if parent.is_none() {
                return Ok(false);
            }
            if phase == StablePhase::Published
                && !original.inspect(|node| Ok(node.detached_parent().is_some()))?
            {
                return Ok(false);
            }
            self.reclaim(original.id(), mode)?;
            return Ok(true);
        }
        let pending = self
            .state
            .acquire(|slot| slot.ledger.get().map(|record| record.node.locator))?;
        let Some(original) = pending else {
            return Ok(false);
        };
        if !original.inspect(|node| Ok(node.detached_parent().is_some()))? {
            return Ok(false);
        }
        self.reclaim(original.id(), mode)?;
        Ok(true)
    }

    fn reclaim_resident(
        &'static self,
        sequence: NonZeroU64,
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
        if let AncestryLocator::Origin(origin) = self.ancestry(sequence, Probe::Topology)? {
            origin.plan(&mut plan);
        }
        if let Some(parent) = parent {
            parent.plan(&mut plan)?;
            parent.plan_edges(&mut plan);
        }
        plan.acquire(mode, |held| self.reclaim_locked(held, sequence, parent))?
    }

    fn reclaim_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        sequence: NonZeroU64,
        parent: Option<PendLocator>,
    ) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        let state = held.access(&self.state).ok_or(Error::Protection)?;
        state.ready_to_reclaim(sequence, self.references.load(Ordering::Acquire))?;
        let target = state.pend(sequence)?.node.locator;
        let node = state.node_access(sequence)?;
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

    fn pooled_receipt(&self) -> Result<Option<StableKey<'static>>, Error> {
        self.state.acquire(|slot| match slot.ledger {
            Ledger::Pooled(key) => Ok(key),
            _ => Err(Error::Protection),
        })?
    }

    // The original Pool owns the base and its detached publication. This
    // supply position retains only the issue receipt until typed return.
    fn reclaim_pooled(&'static self, sequence: NonZeroU64, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        let supply = self.pool.expect("original typed supply");
        let pool = supply.records;
        let key = self.pooled_receipt()?.ok_or(Error::Receiver)?;
        if key.publication() != sequence {
            return Err(Error::Receiver);
        }
        let target = PendLocator::pooled(&supply.scope, key);
        let (parent, origin, phase) = pool
            .inspect_managed(key, |record, phase| {
                (
                    record.node.ancestry.parent(),
                    record.node.ancestry.origin(),
                    phase,
                )
            })
            .map_err(lookup_error)?;
        if phase == StablePhase::Published {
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
                let slot = held.access(&self.state).ok_or(Error::Protection)?;
                if !matches!(slot.ledger, Ledger::Pooled(Some(original)) if original == key) {
                    return Err(Error::Receiver);
                }
                pool.detach_managed_held(held, key).map_err(lookup_error)?;
                if let Some(parent) = parent {
                    parent.finish_reclaim(held, target);
                }
                if let Some(origin) = origin {
                    origin.release_root(held, target);
                }
                Ok(())
            })??;
        }
        self.return_pooled(key, mode)
    }

    // The Node's actual Turn and its plan pin have both ended. Only now
    // may the original detached allocation be moved out for destruction.
    #[inline(never)]
    fn return_pooled(&'static self, key: StableKey<'static>, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send + Sync,
    {
        let pool = self.pool.expect("original typed supply").records;
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        let _ = pool.plan(&mut plan);
        let record = plan.acquire(mode, |held| {
            let slot = held.access(&self.state).ok_or(Error::Protection)?;
            if !matches!(slot.ledger, Ledger::Pooled(Some(original)) if original == key) {
                return Err(Error::Receiver);
            }
            let record = pool.take_managed_held(held, key).map_err(lookup_error)?;
            held.access(&self.state)
                .expect("original supply position")
                .ledger = Ledger::Pooled(None);
            Ok(record)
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
        let original = if let Some(pool) = self.pool {
            let Some(key) = self.pooled_receipt()? else {
                return Ok(None);
            };
            let phase = pool
                .records
                .inspect_managed(key, |_, phase| phase)
                .map_err(lookup_error)?;
            (phase == StablePhase::Published).then(|| PendLocator::pooled(&pool.scope, key))
        } else {
            self.state
                .acquire(|slot| slot.ledger.get().map(|record| record.node.locator))?
        };
        let Some(original) = original else {
            return Ok(None);
        };
        if original.is_shut()? {
            Ok(Some(Sweep(original)))
        } else {
            Ok(None)
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/record.rs"]
mod tests;
