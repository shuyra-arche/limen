//! Public word interpretation belongs to the original Cage, not Pend.
//! Each prepaid holding position has at most one exported word for its
//! current native generation; the sidecar holds no additional authority.

use limen_treaty::model::Handle;

use super::{
    BindingRef, CageLocator, CageOwner, Error, Generation, LocalHandle, State, TurnAccess,
};

#[derive(Clone, Copy)]
pub(super) struct WirePosition {
    handle: Handle,
    generation: Generation,
}

impl State {
    fn wire_positions(&mut self) -> impl Iterator<Item = &mut Option<WirePosition>> {
        self.positions.resident.wire.iter_mut().chain(
            self.positions
                .supplied
                .iter_mut()
                .flat_map(|segment| segment.get_mut().0.wire.iter_mut()),
        )
    }
}

impl CageOwner {
    /// Publish a wire word for an already installed local holding. Reusing
    /// the same exact holding returns its existing word, not a new holding.
    pub fn expose_handle(&self, local: LocalHandle) -> Result<Handle, Error> {
        let cage = self.reference();
        if local.cage != cage.id() {
            return Err(Error::StaleHandle);
        }
        cage.storage.state.acquire(|state| {
            cage.check(state)?;
            state.check_open()?;
            state.expose(local)
        })?
    }
}

impl CageLocator {
    pub(crate) fn wire_handle(
        self,
        held: &mut TurnAccess<'_>,
        handle: Handle,
        binding: Option<BindingRef>,
    ) -> Result<LocalHandle, Error> {
        let state = self.source_state(held, binding)?;
        let (slot, record) = state
            .wire_positions()
            .enumerate()
            .find_map(|(slot, record)| {
                record
                    .filter(|record| record.handle == handle)
                    .map(|record| (slot, record))
            })
            .ok_or(Error::StaleHandle)?;
        let original = LocalHandle {
            cage: self.id(),
            slot,
            generation: record.generation,
        };
        // The original holding may already have settled or been replaced.
        // An old sidecar word never stands in for this live check.
        state.holding(original)?;
        Ok(original)
    }
}

impl State {
    pub(super) fn expose(&mut self, local: LocalHandle) -> Result<Handle, Error> {
        self.holding(local)?;
        let previous = self
            .wire_positions()
            .nth(local.slot)
            .ok_or(Error::StaleHandle)?;
        if let Some(previous) = *previous
            && previous.generation == local.generation
        {
            return Ok(previous.handle);
        }
        let next = self
            .wire_last
            .checked_add(1)
            .ok_or(Error::IdentityExhausted)?;
        let handle = Handle::from_word(next).expect("nonzero successor");
        // The holding and sidecar have equal prepaid position ranges.
        let slot = self
            .wire_positions()
            .nth(local.slot)
            .expect("checked sidecar slot");
        *slot = Some(WirePosition {
            handle,
            generation: local.generation,
        });
        self.wire_last = next;
        Ok(handle)
    }
}

impl CageLocator {
    pub(crate) fn check_exports(self, held: &mut TurnAccess<'_>, count: u64) -> Result<(), Error> {
        self.locked(held)?
            .wire_last
            .checked_add(count)
            .ok_or(Error::IdentityExhausted)?;
        Ok(())
    }
    pub(crate) fn export_installed(self, held: &mut TurnAccess<'_>, handle: LocalHandle) -> Handle {
        assert_eq!(handle.cage, self.id());
        self.locked(held)
            .expect("original Cage")
            .expose(handle)
            .expect("prepaid wire export")
    }
}
