//! Private Fresh generations and retained Existing targets for Unit construction.

use super::{Binding, CageBorrow, CageOwner, Error, State, TurnAccess, TurnPlan};
use super::{CageLocator, CageStorage};

/// The trusted constructor supplies either vacant resident storage or the exact
/// generation of an existing namespace whose binding gate will be rechecked.
#[derive(Clone, Copy)]
pub enum CageTarget {
    Fresh(&'static CageStorage),
    Existing(CageLocator),
}

impl PartialEq for CageTarget {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Fresh(left), Self::Fresh(right)) => core::ptr::eq(*left, *right),
            (Self::Existing(left), Self::Existing(right)) => left == right,
            _ => false,
        }
    }
}

impl Eq for CageTarget {}

impl CageTarget {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        let storage = match self {
            Self::Fresh(storage) => storage,
            Self::Existing(reference) => reference.position.storage,
        };
        plan.include(&storage.state);
    }

    /// Put the sole Fresh preparation or an Existing retention in the
    /// original request before its protection is released.
    pub(crate) fn prepare(self, held: &mut TurnAccess<'_>) -> Result<PreparedCage, Error> {
        match self {
            Self::Fresh(storage) => {
                let state = held.access(&storage.state).ok_or(Error::Protection)?;
                Ok(PreparedCage {
                    target: self,
                    reference: storage.initialize(state)?,
                    retention: None,
                })
            }
            Self::Existing(reference) => {
                reference.locked(held)?.check_open()?;
                Ok(PreparedCage {
                    target: self,
                    reference,
                    retention: Some(CageBorrow::acquire(&reference.position.storage.borrows)?),
                })
            }
        }
    }

    /// In a single uninterrupted commit the Turn already retains Existing
    /// storage. Existing synchronous callers need no temporary borrow slot.
    pub(crate) fn prepare_now(self, held: &mut TurnAccess<'_>) -> Result<PreparedCage, Error> {
        match self {
            Self::Fresh(_) => self.prepare(held),
            Self::Existing(reference) => {
                reference.locked(held)?.check_open()?;
                Ok(PreparedCage {
                    target: self,
                    reference,
                    retention: None,
                })
            }
        }
    }
}

#[must_use]
pub(crate) struct PreparedCage {
    target: CageTarget,
    reference: CageLocator,
    retention: Option<CageBorrow>,
}

impl PreparedCage {
    fn private<'a>(&self, held: &'a mut TurnAccess<'_>) -> &'a mut State {
        let state = held
            .access(&self.reference.position.storage.state)
            .expect("prepared Cage Turn");
        state.check_prepared(self.reference.position.generation);
        state
    }

    pub(crate) fn bind(&self, held: &mut TurnAccess<'_>) -> Result<Binding, Error> {
        match self.target {
            CageTarget::Existing(reference) => reference.bind(held),
            CageTarget::Fresh(_) => self.reference.allocate_binding(self.private(held)),
        }
    }

    /// The Unit now owns its one binding, under the same Turns.
    pub(crate) fn publish(self, held: &mut TurnAccess<'_>) -> Option<CageOwner> {
        match self.target {
            CageTarget::Existing(_) => {
                drop(self.retention);
                None
            }
            CageTarget::Fresh(_) => {
                let state = self.private(held);
                assert_eq!(state.positions.bindings(), 1);
                self.reference
                    .position
                    .storage
                    .open_prepared(state, self.reference.position.generation);
                Some(CageOwner(self.reference))
            }
        }
    }

    /// The candidate has no public handles, receives or supplied segments.
    /// A failed joint binding has already returned its private position.
    pub(crate) fn cancel(self, held: &mut TurnAccess<'_>) {
        if let CageTarget::Fresh(_) = self.target {
            let state = self.private(held);
            assert_eq!(state.positions.bindings(), 0);
            state.cancel_prepared(self.reference.position.generation);
        }
        drop(self.retention);
    }
}
