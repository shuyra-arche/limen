//! Prepaid receiver of one revocable ordinary access preparation.
use super::super::{AccessId, CellAccess, CellSlot, Error, TurnLock, TurnMode, TurnWorkspace};
#[cfg(any(limen_target, test))]
use super::{super::CellOrigin, Audience};

pub(in crate::basis::cell) struct Preparation {
    #[cfg(any(limen_target, test))]
    pub(in crate::basis::cell) audience: Option<Audience>,
    pub(in crate::basis::cell) slot: &'static CellSlot,
    // The direct root belongs to this exact construction and Cell generation.
    // No additional authority or independent holding is created by preparation.
    #[cfg(any(limen_target, test))]
    pub(in crate::basis::cell) source: &'static CellOrigin,
    pub(in crate::basis::cell) access: CellAccess,
}

/// Actual durable receiving position for one ordinary prepared access. The
/// original Cell and this receiver jointly publish and cancel its linear
/// credential. An AccessId returned to an observer is not that credential.
pub struct AccessPreparation(pub(in crate::basis::cell) TurnLock<Option<Preparation>>);

impl AccessPreparation {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn observe(&self) -> Result<Option<AccessId>, Error> {
        Ok(self
            .0
            .acquire(|state| state.as_ref().map(|p| p.access.id))?)
    }

    /// Cancel only the exact unaccepted preparation. Revocation and release
    /// of its source holding cannot invalidate this settlement path.
    pub fn cancel(&self, id: AccessId, mode: TurnMode) -> Result<(), Error> {
        let slot = self.0.acquire(|state| {
            state
                .as_ref()
                .filter(|p| p.access.id == id)
                .map(|p| p.slot)
                .ok_or(Error::Scope)
        })??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original access receiver");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (preparation, locked) = slot.together(held, &self.0);
            let original = preparation
                .as_ref()
                .filter(|p| p.access.id == id)
                .ok_or(Error::Scope)?;
            let cell = id.0.scope();
            let state = locked.state;
            if !core::ptr::eq(slot, original.slot)
                || cell.slot != core::ptr::from_ref(slot).addr()
                || state.generation != Some(cell.generation)
            {
                return Err(Error::Scope);
            }
            let slot = state.ordinary_mut()?;
            slot.record()?;
            slot.accesses.cancel(&original.access, self)?;
            *preparation = None;
            Ok(())
        })?
    }
}

impl Default for AccessPreparation {
    fn default() -> Self {
        Self::new()
    }
}
