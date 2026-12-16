//! Handle positions and settlement of exact installed holdings.

use core::any::TypeId;

use crate::basis::pend::{
    self, HeldPend, HoldingAccess, HoldingOwner, HoldingPosition, PendLocator, PositionRef,
    PositionSeal,
};

use super::{
    BindingRef, CageId, CageLocator, CageStorage, Error, Generation, State, TurnAccess, TurnPlan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalHandle {
    pub(super) cage: CageId,
    pub(super) slot: usize,
    pub(super) generation: Generation,
}

impl HoldingOwner for CageStorage {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.state);
    }

    fn accepts_permit(&self, _permit: TypeId) -> bool {
        true
    }

    fn check_distribution(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<(), pend::Error> {
        let state = self.handle_state(held, epoch)?;
        match state.lifecycle.check_open() {
            Ok(()) => Ok(()),
            Err(Error::Shutting) => Err(pend::Error::DistributionClosed),
            Err(_) => Err(pend::Error::Receiver),
        }
    }

    fn inspect<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a HoldingPosition, pend::Error> {
        Ok(self.protected_position(held, epoch, index)?)
    }

    fn withdraw(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        _seal: PositionSeal,
    ) -> Result<HeldPend, pend::Error> {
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
        _seal: PositionSeal,
    ) {
        self.protected_position(held, epoch, index)
            .expect("protected receive position")
            .accept(generation, holding)
    }
}

impl CageStorage {
    fn handle_state<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<&'a mut State, pend::Error> {
        let state = held.access(&self.state).ok_or(pend::Error::Protection)?;
        if epoch.is_none() || state.lifecycle.live() != epoch {
            return Err(pend::Error::Receiver);
        }
        Ok(state)
    }

    fn protected_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
    ) -> Result<&'a mut HoldingPosition, pend::Error> {
        self.handle_state(held, epoch)?
            .handle_positions()
            .nth(index)
            .ok_or(pend::Error::Receiver)
    }
}

impl State {
    pub(super) fn handle_positions(&mut self) -> impl Iterator<Item = &mut HoldingPosition> {
        self.positions.resident.handles.iter_mut().chain(
            self.positions
                .supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.handles.iter_mut()),
        )
    }

    pub(super) fn handle(&mut self, id: LocalHandle) -> Result<&mut HoldingPosition, Error> {
        let original = self
            .handle_positions()
            .nth(id.slot)
            .ok_or(Error::StaleHandle)?;
        if original.generation() != Some(id.generation) {
            return Err(Error::StaleHandle);
        }
        Ok(original)
    }

    pub(super) fn holding(&mut self, id: LocalHandle) -> Result<&HeldPend, Error> {
        self.handle(id)?.holding().ok_or(Error::StaleHandle)
    }
}

impl CageLocator {
    pub(super) fn position(self, index: usize) -> PositionRef {
        PositionRef::new(self.storage, Some(self.generation), index)
    }

    pub(crate) fn holding<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        binding: Option<BindingRef>,
    ) -> Result<HoldingAccess<Permit>, Error> {
        if handle.cage != self.id() {
            return Err(Error::StaleHandle);
        }
        let state = self.source_state(held, binding)?;
        state
            .holding(handle)?
            .access(self.position(handle.slot), handle.generation)
            .ok_or(Error::TypeMismatch)
    }

    pub(crate) fn prepare_release(self, handle: LocalHandle) -> Result<HandleRelease, Error> {
        if handle.cage != self.id() {
            return Err(Error::StaleHandle);
        }
        self.storage.state.acquire(|state| {
            self.check(state)?;
            Ok(HandleRelease {
                reference: self,
                handle,
                pend: state.holding(handle)?.locator(),
            })
        })?
    }
}

/// Keep the local identity and the exact Pend needed for planning. Rebuild
/// the position from the original Cage only after binding revalidation.
pub(crate) struct HandleRelease {
    reference: CageLocator,
    pub(super) handle: LocalHandle,
    pend: PendLocator,
}

impl HandleRelease {
    /// Capture only the original occupied generation. The final Turn must
    /// still validate this candidate against the actual installed holding.
    pub(super) fn at(
        reference: CageLocator,
        slot: usize,
        position: &HoldingPosition,
    ) -> Option<Self> {
        let pend = position.holding()?.locator();
        let handle = LocalHandle {
            cage: reference.id(),
            slot,
            generation: position.generation().expect("original handle"),
        };
        Some(Self {
            reference,
            handle,
            pend,
        })
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.reference.plan(plan);
        self.pend.plan(plan)?;
        Ok(())
    }

    pub(crate) fn settle(
        self,
        held: &mut TurnAccess<'_>,
        binding: Option<BindingRef>,
    ) -> Result<(), Error> {
        let reference = self.reference;
        let state = reference.locked(held)?;
        if let Some(binding) = binding {
            reference.check_binding(state, binding)?;
        }
        if state.holding(self.handle)?.locator() != self.pend {
            return Err(Error::StaleHandle);
        }
        Ok(reference
            .position(self.handle.slot)
            .release(held, self.handle.generation, self.pend)?)
    }
}
