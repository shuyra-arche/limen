//! A linear Pend holding and an observation of its exact position.

use core::any::Any;
#[cfg(any(limen_cooperative, test))]
use core::any::TypeId;

use super::*;

/// A resident Pend can settle its holding without knowing the resource domain.
pub(super) trait PendStorage: Any + Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut Branch, Error>;
    fn is_shut(&self, generation: Generation) -> Result<bool, Error>;
    fn parent(&self, generation: Generation) -> Result<Option<BranchLocator>, Error>;
    fn references(&self) -> &AtomicUsize;
    fn observe(&self, generation: Generation) -> Result<RecordObservation, Error>;
    fn consume(&self, held: &mut TurnAccess<'_>, generation: Generation) -> Result<(), Error>;
    #[cfg(any(limen_cooperative, test))]
    fn permit_type(&self) -> TypeId;
    #[cfg(any(limen_cooperative, test))]
    fn ledger<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut dyn Any, Error>;
}

impl<Permit: Copy + Send, Placement: Send + 'static> PendStorage
    for BranchStorage<Permit, Placement>
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        BranchStorage::plan(self, plan);
    }

    fn branch<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut Branch, Error> {
        let slot = held.access(&self.0).ok_or(Error::Protection)?;
        slot.pend(generation)?;
        Ok(&mut slot.branch)
    }

    fn is_shut(&self, generation: Generation) -> Result<bool, Error> {
        self.0.acquire(|slot| {
            slot.pend(generation)?;
            Ok(slot.branch.check_open().is_err())
        })?
    }

    fn parent(&self, generation: Generation) -> Result<Option<BranchLocator>, Error> {
        self.0.acquire(|slot| {
            slot.pend(generation)?;
            Ok(slot.branch.parent.map(|parent| parent.branch))
        })?
    }

    fn references(&self) -> &AtomicUsize {
        &self.1
    }

    fn observe(&self, generation: Generation) -> Result<RecordObservation, Error> {
        self.0.acquire(|slot| {
            Ok(RecordObservation {
                holdings: slot.pend(generation)?.holding_count(),
                revoked: slot.branch.check_open() == Err(Error::Revoked),
            })
        })?
    }

    fn consume(&self, held: &mut TurnAccess<'_>, generation: Generation) -> Result<(), Error> {
        held.access(&self.0)
            .ok_or(Error::Protection)?
            .pend_mut(generation)?
            .consume()?;
        Ok(())
    }

    #[cfg(any(limen_cooperative, test))]
    fn permit_type(&self) -> TypeId {
        TypeId::of::<Permit>()
    }

    #[cfg(any(limen_cooperative, test))]
    fn ledger<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<&'a mut dyn Any, Error> {
        Ok(held
            .access(&self.0)
            .ok_or(Error::Protection)?
            .pend_mut(generation)?)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct PendLocator(pub(super) BranchLocator);

impl PendLocator {
    pub(super) fn consume(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.storage.consume(held, self.0.generation)
    }

    #[cfg(any(limen_cooperative, test))]
    fn has_permit<Permit: 'static>(self) -> bool {
        self.0.storage.permit_type() == TypeId::of::<Permit>()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn ledger<'a, Permit: Copy + 'static>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut Pend<Permit>, Error> {
        self.0
            .storage
            .ledger(held, self.0.generation)?
            .downcast_mut()
            .ok_or(Error::Receiver)
    }
}

/// Exactly one contribution to the original Pend's holding count. Moving it
/// between positions preserves that contribution. Only Pend may create it
/// or end its contribution under the original ledger's Turn.
pub(super) struct HeldPend(pub(super) PendLocator);

pub struct HoldingPosition {
    generation: Option<Generation>,
    state: PositionState,
}

enum PositionState {
    Vacant,
    #[cfg(limen_cooperative)]
    Reserved,
    #[cfg_attr(
        not(any(limen_cooperative, test)),
        expect(dead_code, reason = "only cooperative targets publish branch holdings")
    )]
    Held(HeldPend),
}

impl HoldingPosition {
    pub(in crate::basis) const EMPTY: Self = Self {
        generation: None,
        state: PositionState::Vacant,
    };

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn is_vacant(&self) -> bool {
        matches!(self.state, PositionState::Vacant)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn next_generation(&self) -> Result<Generation, Error> {
        if !self.is_vacant() {
            return Err(Error::Installed);
        }
        Generation::next(self.generation).ok_or(Error::Exhausted)
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn generation(&self) -> Option<Generation> {
        self.generation
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn reserve(&mut self, generation: Generation) {
        assert_eq!(self.next_generation(), Ok(generation));
        self.generation = Some(generation);
        self.state = PositionState::Reserved;
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn is_reserved(&self) -> bool {
        matches!(self.state, PositionState::Reserved)
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn cancel_reservation(&mut self) {
        assert!(self.is_reserved());
        self.state = PositionState::Vacant;
    }

    fn holding(&self) -> Option<&HeldPend> {
        if let PositionState::Held(holding) = &self.state {
            Some(holding)
        } else {
            None
        }
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn observe(&self, position: PositionRef) -> Option<ErasedHoldingRef> {
        Some(ErasedHoldingRef {
            position,
            generation: self.generation?,
            pend: self.holding()?.0,
        })
    }
}

pub(in crate::basis) trait PositionAccess: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error>;
}

impl<Permit: Copy + Send> PositionAccess for DirectSlot<Permit> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        BranchStorage::plan(self, plan);
    }

    fn position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, Error> {
        assert_eq!((epoch, index), (None, 0));
        Ok(&mut held.access(&self.0).ok_or(Error::Protection)?.placement)
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct PositionRef {
    storage: &'static dyn PositionAccess,
    epoch: Option<Generation>,
    index: usize,
}

impl PartialEq for PositionRef {
    fn eq(&self, other: &Self) -> bool {
        ptr::addr_eq(self.storage, other.storage)
            && self.epoch == other.epoch
            && self.index == other.index
    }
}

impl PositionRef {
    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) const fn new(
        storage: &'static dyn PositionAccess,
        epoch: Option<Generation>,
        index: usize,
    ) -> Self {
        Self {
            storage,
            epoch,
            index,
        }
    }

    #[cfg(limen_cooperative)]
    pub(in crate::basis) fn reserved(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<Installation, Error> {
        let position = self.storage.position(held, self.epoch, self.index)?;
        if position.generation != Some(generation) || !position.is_reserved() {
            return Err(Error::Receiver);
        }
        Ok(Installation {
            position: self,
            generation,
        })
    }

    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
    }

    pub(super) fn get(
        self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<PendLocator, Error> {
        let position = self.storage.position(held, self.epoch, self.index)?;
        if position.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        Ok(position.holding().ok_or(Error::Exhausted)?.0)
    }

    pub(super) fn take(self, held: &mut TurnAccess<'_>) -> HeldPend {
        let position = self
            .storage
            .position(held, self.epoch, self.index)
            .expect("checked holding position");
        let PositionState::Held(holding) =
            core::mem::replace(&mut position.state, PositionState::Vacant)
        else {
            unreachable!("checked holding")
        };
        holding
    }

    #[cfg(any(limen_cooperative, test))]
    pub(super) fn prepare(self, held: &mut TurnAccess<'_>) -> Result<Installation, Error> {
        let generation = self
            .storage
            .position(held, self.epoch, self.index)?
            .next_generation()?;
        Ok(Installation {
            position: self,
            generation,
        })
    }
}

#[cfg(any(limen_cooperative, test))]
pub(in crate::basis) struct Installation {
    position: PositionRef,
    generation: Generation,
}

#[cfg(any(limen_cooperative, test))]
impl Installation {
    pub(super) fn install<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HeldPend,
    ) -> HoldingAccess<Permit> {
        let pend = holding.0;
        assert!(pend.has_permit::<Permit>(), "original holding type");
        let position = self
            .position
            .storage
            .position(held, self.position.epoch, self.position.index)
            .expect("protected holding position");
        match position.state {
            PositionState::Vacant => assert_eq!(position.next_generation(), Ok(self.generation)),
            #[cfg(limen_cooperative)]
            PositionState::Reserved => assert_eq!(position.generation, Some(self.generation)),
            PositionState::Held(_) => unreachable!("preflighted holding position"),
        }
        position.generation = Some(self.generation);
        position.state = PositionState::Held(holding);
        HoldingAccess(HoldingLocator {
            slot: self.position,
            generation: self.generation,
            pend,
            permit: core::marker::PhantomData,
        })
    }
}

/// An exact position observation. A typed projection checks the original
/// storage's type and still needs the original position in the final Turn.
#[cfg(limen_cooperative)]
#[derive(Clone, Copy, PartialEq)]
pub(in crate::basis) struct ErasedHoldingRef {
    position: PositionRef,
    generation: Generation,
    pend: PendLocator,
}

#[cfg(limen_cooperative)]
impl ErasedHoldingRef {
    pub(in crate::basis) fn typed<Permit: Copy>(self) -> Option<HoldingAccess<Permit>> {
        if !self.pend.has_permit::<Permit>() {
            return None;
        }
        Some(HoldingAccess(HoldingLocator {
            slot: self.position,
            generation: self.generation,
            pend: self.pend,
            permit: core::marker::PhantomData,
        }))
    }

    pub(in crate::basis) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.position.plan(plan);
        self.pend.0.plan(plan);
    }

    pub(in crate::basis) fn release(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if self.position.get(held, self.generation)? != self.pend {
            return Err(Error::Receiver);
        }
        self.pend.consume(held)?;
        let _settled = self.position.take(held);
        Ok(())
    }
}

#[cfg(any(limen_cooperative, test))]
pub(crate) enum DeliveryMode {
    Share,
    Transfer,
}

/// Acting access to one exact installation. Copying this locator does not
/// add another contribution to the original ledger.
pub struct HoldingAccess<Permit: 'static>(pub(super) HoldingLocator<Permit>);

impl<Permit> Clone for HoldingAccess<Permit> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<Permit> Copy for HoldingAccess<Permit> {}

impl<Permit> PartialEq for HoldingAccess<Permit> {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<Permit> Eq for HoldingAccess<Permit> {}

impl<Permit: Copy> HoldingAccess<Permit> {
    pub fn reference(self) -> HoldingLocator<Permit> {
        self.0
    }

    pub fn pend_id(self) -> PendId {
        self.0.pend_id()
    }

    pub fn branch_id(self) -> BranchId {
        self.0.pend.0.id()
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.0.plan(plan)
    }

    pub(crate) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.slot.plan(plan);
        self.0.pend.0.plan(plan);
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn resolve(self, held: &mut TurnAccess<'_>) -> Result<Permit, Error> {
        self.0.resolve(held)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn deliver(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static DirectSlot<Permit>,
        mode: DeliveryMode,
    ) -> Result<Self, Error>
    where
        Permit: Send,
    {
        let receiver = PositionRef::new(receiver, None, 0).prepare(held)?;
        self.deliver_to(held, receiver, mode)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn deliver_to(
        self,
        held: &mut TurnAccess<'_>,
        receiver: Installation,
        mode: DeliveryMode,
    ) -> Result<Self, Error> {
        self.resolve(held)?;
        let pend = self.0.pend;
        let holding = match mode {
            DeliveryMode::Transfer => self.0.slot.take(held),
            DeliveryMode::Share => {
                pend.ledger::<Permit>(held)?.share()?;
                HeldPend(pend)
            }
        };
        Ok(receiver.install(held, holding))
    }

    #[cfg(any(limen_cooperative, test))]
    pub(crate) fn derive(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static DirectSlot<Permit>,
        narrowed: Permit,
    ) -> Result<(Self, BranchRevoker), Error>
    where
        Permit: Send,
    {
        let destination = PositionRef::new(receiver, None, 0).prepare(held)?;
        self.derive_into(held, receiver, destination, narrowed)
    }

    #[cfg(any(limen_cooperative, test))]
    pub(in crate::basis) fn derive_into<Placement: Send + 'static>(
        self,
        held: &mut TurnAccess<'_>,
        storage: &'static BranchStorage<Permit, Placement>,
        receiver: Installation,
        narrowed: Permit,
    ) -> Result<(Self, BranchRevoker), Error>
    where
        Permit: Send,
    {
        self.resolve(held)?;
        let parent = self.0.pend.0;
        if usize::from(parent.depth) == MAX_DEPTH {
            return Err(Error::Capacity);
        }
        let index = parent.get(held)?.children.prepare()?;
        let child = storage.publish_authority(held, narrowed, Some(parent))?;
        let original = parent.get(held).expect("checked parent");
        original.children.insert(index, child.0);
        original.retained_children += 1;
        Ok((
            receiver.install(held, HeldPend(child)),
            BranchRevoker {
                target: child.0,
                authority: parent,
            },
        ))
    }

    pub(crate) fn release_locked(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.0.check_holding(held)?;
        self.0.slot.get(held, self.0.generation)?.consume(held)?;
        let _settled = self.0.slot.take(held);
        Ok(())
    }

    pub fn release(self) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan_release(&mut plan);
        plan.acquire(TurnMode::Fast, |held| self.release_locked(held))?
    }

    /// Retain the original storage for a scoped observation. The borrow is
    /// returned on scope exit and cannot escape. An unsafe stack-abandonment
    /// entry must not cover this scope.
    pub fn with_borrow<R>(
        self,
        mode: TurnMode,
        observe: impl FnOnce(&StorageBorrow) -> R,
    ) -> Result<R, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.0.slot.plan(&mut plan);
        let original = self.0.pend.0;
        original.plan(&mut plan);
        let borrow = plan.acquire(mode, |held| {
            self.0.check_holding(held)?;
            original.get(held)?;
            let references = original.storage.references();
            if references.load(Ordering::Relaxed) == REFERENCE_LIMIT {
                return Err(Error::References);
            }
            references.fetch_add(1, Ordering::Relaxed);
            Ok(StorageBorrow(original))
        })??;
        Ok(observe(&borrow))
    }
}
