//! Typed ledgers, permanent record anchors, and their supply and return.

use core::any::TypeId;
use core::{
    any::Any,
    num::NonZeroUsize,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::metal::memory::allocator::treaty::pool::{Occupied, Pool, Reservation};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{
    Error,
    branch::{Ancestry, Branch},
    holding::{HoldingOwner, HoldingPosition},
    reference::RecordObservation,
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

enum HoldingState {
    Held(NonZeroUsize),
    Exhausted,
}

/// Typed authorization ledger supplied by a resident position or its
/// original Pool. Only a domain issuer may publish a value.
pub struct Pend<Permit> {
    permit: Permit,
    holding: HoldingState,
}

impl<Permit: Copy> Pend<Permit> {
    pub(super) fn held(permit: Permit) -> Self {
        Self {
            permit,
            holding: HoldingState::Held(NonZeroUsize::MIN),
        }
    }

    pub(super) fn is_held(&self) -> bool {
        self.holding_count() != 0
    }

    pub(super) fn holding_count(&self) -> usize {
        match self.holding {
            HoldingState::Held(count) => count.get(),
            HoldingState::Exhausted => 0,
        }
    }

    pub(super) fn resolve(&self) -> Result<Permit, Error> {
        if !self.is_held() {
            return Err(Error::Exhausted);
        }
        Ok(self.permit)
    }

    pub(super) fn share(&mut self) -> Result<(), Error> {
        let HoldingState::Held(count) = self.holding else {
            return Err(Error::Exhausted);
        };
        self.holding = HoldingState::Held(count.checked_add(1).ok_or(Error::Capacity)?);
        Ok(())
    }

    pub(super) fn consume(&mut self) -> Result<Permit, Error> {
        let HoldingState::Held(count) = self.holding else {
            return Err(Error::Exhausted);
        };
        self.holding = match NonZeroUsize::new(count.get() - 1) {
            Some(remaining) => HoldingState::Held(remaining),
            None => HoldingState::Exhausted,
        };
        Ok(self.permit)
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

    pub(super) fn consume(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.storage.consume(held, self.generation)
    }

    pub(super) fn has_permit<Permit: 'static>(self) -> bool {
        self.storage.permit_type() == TypeId::of::<Permit>()
    }

    pub(super) fn ledger<'a, Permit: Copy + 'static>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut Pend<Permit>, Error> {
        self.storage
            .ledger(held, self.generation)?
            .downcast_mut()
            .ok_or(Error::Receiver)
    }
}

pub(super) enum Probe {
    Topology,
    Grant { require_holding: bool },
}

/// A resident Pend can settle its holding without knowing the resource domain.
pub(super) trait PendStorage: Any + Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut Branch, Error>;
    fn is_shut(&self, generation: Generation) -> Result<bool, Error>;
    fn ancestry(&self, generation: Generation, probe: Probe) -> Result<Ancestry, Error>;
    fn references(&self) -> &AtomicUsize;
    fn observe(&self, generation: Generation) -> Result<RecordObservation, Error>;
    fn consume(&self, held: &mut TurnAccess<'_>, generation: Generation) -> Result<(), Error>;
    fn permit_type(&self) -> TypeId;
    fn ledger<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut dyn Any, Error>;
}

impl<Permit: Copy + Send, Placement: Send + 'static> PendStorage
    for RecordStorage<Permit, Placement>
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        RecordStorage::plan(self, plan);
    }

    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut Branch, Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        slot.pend(generation)?;
        Ok(&mut slot.branch)
    }

    fn is_shut(&self, generation: Generation) -> Result<bool, Error> {
        self.state.acquire(|slot| {
            slot.pend(generation)?;
            Ok(slot.branch.check_open().is_err())
        })?
    }

    fn ancestry(&self, generation: Generation, probe: Probe) -> Result<Ancestry, Error> {
        self.state.acquire(|slot| {
            let ledger = slot.pend(generation)?;
            if let Probe::Grant { require_holding } = probe {
                slot.branch.check_open()?;
                if require_holding && !ledger.is_held() {
                    return Err(Error::Exhausted);
                }
            }
            Ok(slot.branch.ancestry)
        })?
    }

    fn references(&self) -> &AtomicUsize {
        &self.borrows
    }

    fn observe(&self, generation: Generation) -> Result<RecordObservation, Error> {
        self.state.acquire(|slot| {
            Ok(RecordObservation {
                holdings: slot.pend(generation)?.holding_count(),
                revoked: slot.branch.check_open() == Err(Error::Revoked),
            })
        })?
    }

    fn consume(&self, held: &mut TurnAccess<'_>, generation: Generation) -> Result<(), Error> {
        held.access(&self.state)
            .ok_or(Error::Protection)?
            .pend_mut(generation)?
            .consume()?;
        Ok(())
    }

    fn permit_type(&self) -> TypeId {
        TypeId::of::<Permit>()
    }

    fn ledger<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut dyn Any, Error> {
        Ok(held
            .access(&self.state)
            .ok_or(Error::Protection)?
            .pend_mut(generation)?)
    }
}

impl<Permit: Copy + Send> HoldingOwner for DirectSlot<Permit> {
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

impl<Permit: Copy + Send> DirectSlot<Permit> {
    fn protected_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error> {
        assert_eq!((epoch, index), (None, 0));
        Ok(&mut held.access(&self.state).ok_or(Error::Protection)?.placement)
    }
}

enum Ledger<Permit: 'static> {
    Resident(Option<Pend<Permit>>),
    Pooled {
        record: Option<Occupied<'static, 'static, Pend<Permit>>>,
        preparing: Option<Reservation<'static, 'static, Pend<Permit>>>,
    },
}

impl<Permit> Ledger<Permit> {
    fn get(&self) -> Option<&Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_ref(),
            Self::Pooled { record, .. } => record.as_ref().map(Occupied::get),
        }
    }

    fn get_mut(&mut self) -> Option<&mut Pend<Permit>> {
        match self {
            Self::Resident(record) => record.as_mut(),
            Self::Pooled { record, .. } => record.as_mut().map(Occupied::get_mut),
        }
    }
}

pub(super) struct Slot<Permit: 'static, Placement> {
    pub(super) placement: Placement,
    generation: Option<Generation>,
    ledger: Ledger<Permit>,
    pub(super) branch: Branch,
}

impl<Permit: Copy, Placement> Slot<Permit, Placement> {
    fn pend(&self, generation: Generation) -> Result<&Pend<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.ledger.get().ok_or(Error::Receiver)
    }

    fn pend_mut(&mut self, generation: Generation) -> Result<&mut Pend<Permit>, Error> {
        if self.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        self.ledger.get_mut().ok_or(Error::Receiver)
    }

    fn ready_to_reclaim(&self, generation: Generation, references: usize) -> Result<(), Error> {
        if self.pend(generation)?.is_held() {
            return Err(Error::Installed);
        }
        if references != 0 || !self.branch.can_reclaim() {
            return Err(Error::References);
        }
        Ok(())
    }

    fn next_record(&self, references: usize) -> Result<Generation, Error> {
        if let Some(generation) = self.generation {
            if self.ledger.get().is_some() {
                self.ready_to_reclaim(generation, references)?;
                if matches!(self.ledger, Ledger::Pooled { .. }) {
                    return Err(Error::Installed);
                }
                if self.branch.parent().is_some() || self.branch.origin().is_some() {
                    return Err(Error::References);
                }
            }
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }
}

/// A permanent generation and branch anchor. Only the typed ledger is
/// charged to the original Pool when pooled storage is selected.
pub struct RecordStorage<Permit: 'static, Placement: 'static> {
    state: TurnLock<Slot<Permit, Placement>>,
    borrows: AtomicUsize,
    pool: Option<&'static Pool<'static, Pend<Permit>>>,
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

    pub const fn with_pool(pool: &'static Pool<'static, Pend<Permit>>) -> Self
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

    pub const fn with_pool(pool: &'static Pool<'static, Pend<Permit>>) -> Self
    where
        Permit: Send + Sync,
    {
        Self::pooled((), pool)
    }
}

impl<Permit: Copy, Placement: Send + 'static> RecordStorage<Permit, Placement> {
    pub(in crate::basis) const fn resident(placement: Placement) -> Self {
        Self {
            state: TurnLock::new(Slot {
                placement,
                generation: None,
                ledger: Ledger::Resident(None),
                branch: Branch::OPEN,
            }),
            borrows: AtomicUsize::new(0),
            pool: None,
        }
    }

    const fn pooled(placement: Placement, pool: &'static Pool<'static, Pend<Permit>>) -> Self
    where
        Permit: Send + Sync,
    {
        Self {
            state: TurnLock::new(Slot {
                placement,
                generation: None,
                ledger: Ledger::Pooled {
                    record: None,
                    preparing: None,
                },
                branch: Branch::OPEN,
            }),
            borrows: AtomicUsize::new(0),
            pool: Some(pool),
        }
    }

    pub(crate) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
        if let Some(pool) = self.pool {
            let _ = pool.plan(plan);
        }
    }

    #[cfg(test)]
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
        parent: Option<branch::Parent>,
    ) -> Result<PendLocator, Error>
    where
        Permit: Send,
    {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        let generation = slot.next_record(self.borrows.load(Ordering::Acquire))?;
        if let Some(pool) = self.pool {
            pool.reserve_held(held, &self.state, |slot| {
                let Ledger::Pooled { preparing, .. } = &mut slot.ledger else {
                    unreachable!("original pooled ledger");
                };
                preparing
            })
            .map_err(Error::Pool)?;
            let slot = held
                .access(&self.state)
                .expect("protected ledger preparation");
            let Ledger::Pooled { preparing, .. } = &mut slot.ledger else {
                unreachable!("original pooled ledger");
            };
            let prepared = preparing
                .take()
                .expect("original reservation")
                .initialize(Pend::held(permit));
            assert!(
                prepared
                    .publish_held(held, &self.state, |slot| {
                        let Ledger::Pooled { record, .. } = &mut slot.ledger else {
                            unreachable!("original pooled ledger");
                        };
                        record
                    })
                    .is_ok()
            );
        }
        let slot = held.access(&self.state).expect("protected record");
        match &mut slot.ledger {
            Ledger::Resident(record) => *record = Some(Pend::held(permit)),
            Ledger::Pooled { .. } => {}
        }
        slot.generation = Some(generation);
        slot.branch = Branch::with_parent(parent);
        Ok(PendLocator {
            storage: self,
            generation,
            depth: slot.branch.depth(),
        })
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
            state.ready_to_reclaim(generation, self.borrows.load(Ordering::Acquire))?;
            Ok::<_, Error>(state.branch.parent())
        })??;
        self.reclaim_generation(generation, parent, mode)
    }

    /// Rediscover a published root in its supplier's own position.
    pub(in crate::basis) fn reclaim_origin_root(&'static self, mode: TurnMode) -> Result<(), Error>
    where
        Permit: Send,
    {
        let generation = self.state.acquire(|slot| {
            if slot.branch.origin().is_none() {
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
    /// there. Live holdings, borrows, descendants, or a busy Turn leave
    /// the obligation in place. A concurrent return of that generation
    /// after selection yields Error::Receiver.
    pub fn advance_child_reclamation(&'static self, mode: TurnMode) -> Result<bool, Error>
    where
        Permit: Send,
    {
        let pending = self.state.acquire(|slot| {
            let Some(parent) = slot.branch.detached_parent() else {
                return Ok(None);
            };
            let generation = slot.generation.expect("detached child generation");
            slot.ready_to_reclaim(generation, self.borrows.load(Ordering::Acquire))?;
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
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        if let Ancestry::Origin(origin) = self.ancestry(generation, Probe::Topology)? {
            origin.plan(&mut plan);
        }
        if let Some(pool) = self.pool {
            let _ = pool.plan(&mut plan);
        }
        if let Some(parent) = parent {
            parent.plan(&mut plan);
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
        state.ready_to_reclaim(generation, self.borrows.load(Ordering::Acquire))?;
        if state.branch.parent() != parent {
            return Err(Error::Receiver);
        }
        let target = PendLocator {
            storage: self,
            generation,
            depth: state.branch.depth(),
        };
        let origin = state.branch.origin();
        let parent = state.branch.retirement_parent();
        if let Some(origin) = origin {
            origin.check_reclaim(held)?;
        }
        if let Some(parent) = parent {
            parent.check_reclaim(held, target)?;
        }

        let slot = held.access(&self.state).expect("original protected record");
        match &mut slot.ledger {
            Ledger::Resident(record) => *record = None,
            Ledger::Pooled { record, .. } => {
                let original = record.take().expect("checked pooled ledger");
                if let Err((original, error)) = original.release_trivial_held(held) {
                    let slot = held.access(&self.state).expect("protected pooled ledger");
                    let Ledger::Pooled { record, .. } = &mut slot.ledger else {
                        unreachable!("original pooled ledger");
                    };
                    *record = Some(original);
                    return Err(Error::Pool(error));
                }
            }
        }
        if let Some(parent) = parent {
            parent.finish_reclaim(held, target);
        }
        if let Some(origin) = origin {
            origin.release_root(held, target);
        }
        let state = held.access(&self.state).expect("original protected record");
        state.branch = Branch::OPEN;
        Ok(())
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
            .next_record(self.borrows.load(Ordering::Acquire))
    }

    pub(in crate::basis) fn issue_root(
        &'static self,
        held: &mut TurnAccess<'_>,
        receiver: super::holding::PreparedPosition,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let root = self.publish_record(held, permit, None)?;
        let holding = receiver.install(held, super::holding::HeldPend(root));
        Ok((holding, BranchRevoker::issued(root)))
    }
}

impl<Permit: Copy> DirectSlot<Permit> {
    pub(crate) fn check_publication(&'static self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let slot = held.access(&self.state).ok_or(Error::Protection)?;
        slot.placement.next_generation()?;
        slot.next_record(self.borrows.load(Ordering::Acquire))?;
        Ok(())
    }

    pub(crate) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        permit: Permit,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error>
    where
        Permit: Send,
    {
        let receiver = PositionRef::new(self, None, 0).prepare(held)?;
        let target = self.publish_record(held, permit, None)?;
        let holding = receiver.install(held, HeldPend(target));
        Ok((holding, BranchRevoker::issued(target)))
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
            if state.ledger.get().is_none() || state.branch.check_open().is_ok() {
                return Ok(None);
            }
            Ok(Some(Sweep(PendLocator {
                storage: self,
                generation,
                depth: state.branch.depth(),
            })))
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/record.rs"]
mod tests;
