//! Handle positions and settlement of exact installed holdings.

use core::any::TypeId;

use crate::basis::pend::{
    self, HoldingAccess, HoldingOwner, HoldingPosition, Installed, PendLocator, PositionSeal,
};
use crate::utils::identity::treaty::{Key, Slot};

use super::{
    BindingRef, CageId, CageLocator, CageStorage, Error, Generation, State, TurnAccess, TurnPlan,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LocalHandle(pub(super) Key<CageId>);

impl LocalHandle {
    pub(super) fn at(cage: CageId, position: Key<()>) -> Self {
        Self(position.in_scope(cage))
    }
    /// The original namespace, including its generation. This is only a
    /// location. Request admission still requires the trusted Cage source.
    pub(crate) fn locator(self) -> CageLocator {
        self.0.scope().locator()
    }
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
        match state.check_open() {
            Ok(()) => Ok(()),
            Err(Error::Shutting) => Err(pend::Error::DistributionClosed),
            Err(_) => Err(pend::Error::Receiver),
        }
    }

    fn resolve_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a mut HoldingPosition, pend::Error> {
        self.protected_position(held, epoch, index)
    }
}

impl CageStorage {
    fn handle_state<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<&'a mut State, pend::Error> {
        let state = held.access(&self.state).ok_or(pend::Error::Protection)?;
        if epoch.is_none() || state.live() != epoch {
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

    pub(super) fn handle(&mut self, id: Key<()>) -> Result<&mut HoldingPosition, Error> {
        let original = self
            .handle_positions()
            .nth(id.slot().index())
            .ok_or(Error::StaleHandle)?;
        if original.generation() != Some(id.generation()) {
            return Err(Error::StaleHandle);
        }
        Ok(original)
    }

    pub(super) fn holding(&mut self, id: LocalHandle) -> Result<&Installed, Error> {
        self.handle(id.0.local())?
            .holding()
            .ok_or(Error::StaleHandle)
    }
}

impl CageLocator {
    pub(super) fn prepared(
        self,
        handle: Key<()>,
        held: &mut TurnAccess<'_>,
    ) -> Result<pend::PreparedPosition, Error> {
        Ok((self.position.storage as &'static dyn HoldingOwner)
            .reserved(handle.in_scope(Some(self.position.generation)), held)?)
    }

    pub(crate) fn holding<Permit: Copy>(
        self,
        held: &mut TurnAccess<'_>,
        handle: LocalHandle,
        binding: Option<BindingRef>,
    ) -> Result<HoldingAccess<Permit>, Error> {
        if handle.locator() != self {
            return Err(Error::StaleHandle);
        }
        let state = self.source_state(held, binding)?;
        state
            .holding(handle)?
            .access(
                self.position.storage,
                handle.0.local().in_scope(Some(self.position.generation)),
            )
            .ok_or(Error::TypeMismatch)
    }

    pub(crate) fn prepare_release(self, handle: LocalHandle) -> Result<HandleRelease, Error> {
        if handle.locator() != self {
            return Err(Error::StaleHandle);
        }
        self.position.storage.state.acquire(|state| {
            self.check(state)?;
            Ok(HandleRelease {
                handle,
                pend: state.holding(handle)?.locator(),
            })
        })?
    }
}

/// Keep the local identity and the exact Pend needed for planning. Rebuild
/// the position from the original Cage only after binding revalidation.
pub(crate) struct HandleRelease {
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
        let handle = LocalHandle::at(
            reference.id(),
            Key::new(
                (),
                Slot::new(slot).expect("bounded Cage slot"),
                position.generation().expect("original handle"),
            ),
        );
        Some(Self { handle, pend })
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.handle.locator().plan(plan);
        self.pend.plan(plan)?;
        Ok(())
    }

    pub(crate) fn settle(
        self,
        held: &mut TurnAccess<'_>,
        binding: Option<BindingRef>,
    ) -> Result<(), Error> {
        let reference = self.handle.locator();
        let state = reference.locked(held)?;
        if let Some(binding) = binding {
            reference.check_binding(state, binding)?;
        }
        if state.holding(self.handle)?.locator() != self.pend {
            return Err(Error::StaleHandle);
        }
        Ok(
            (reference.position.storage as &'static dyn HoldingOwner).release(
                self.handle
                    .0
                    .local()
                    .in_scope(Some(reference.position.generation)),
                held,
                self.pend,
            )?,
        )
    }
}
