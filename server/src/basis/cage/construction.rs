//! Private Fresh generations and retained Existing targets for Unit construction.

use super::{
    CageBinding, CageBorrow, CageOwner, CageRef, CageStorage, Error, Phase, State, TurnAccess,
    TurnPlan,
};

/// The trusted constructor supplies either vacant resident storage or the exact
/// generation of an existing namespace whose binding gate will be rechecked.
#[derive(Clone, Copy)]
pub enum CageTarget {
    Fresh(&'static CageStorage),
    Existing(CageRef),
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
            Self::Existing(reference) => reference.storage,
        };
        let _ = plan.insert(&storage.state);
    }

    /// Put the sole Fresh preparation or an Existing retention in the
    /// original request before its protection is released.
    pub(crate) fn prepare(self, held: &mut TurnAccess<'_>) -> Result<PreparedCage, Error> {
        match self {
            Self::Fresh(storage) => {
                let state = held.access(&storage.state).ok_or(Error::Protection)?;
                Ok(PreparedCage {
                    target: self,
                    reference: storage.initialize(state, Phase::Preparing)?,
                    retention: None,
                })
            }
            Self::Existing(reference) => {
                reference.locked(held)?.check_open()?;
                Ok(PreparedCage {
                    target: self,
                    reference,
                    retention: Some(CageBorrow::acquire(&reference.storage.borrows)?),
                })
            }
        }
    }

    /// In a single uninterrupted commit the Turn already retains Existing
    /// storage. Existing synchronous callers need no temporary borrow slot.
    pub(crate) fn bind_now(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(CageBinding, PreparedCage), Error> {
        let prepared = match self {
            Self::Fresh(_) => self.prepare(held)?,
            Self::Existing(reference) => PreparedCage {
                target: self,
                reference,
                retention: None,
            },
        };
        match prepared.bind(held) {
            Ok(binding) => Ok((binding, prepared)),
            Err(error) => {
                prepared.cancel(held);
                Err(error)
            }
        }
    }
}

#[must_use]
pub(crate) struct PreparedCage {
    target: CageTarget,
    reference: CageRef,
    retention: Option<CageBorrow>,
}

impl PreparedCage {
    pub(crate) fn target(&self) -> CageTarget {
        self.target
    }

    fn private<'a>(&self, held: &'a mut TurnAccess<'_>) -> &'a mut State {
        let state = held
            .access(&self.reference.storage.state)
            .expect("prepared Cage Turn");
        assert_eq!(state.generation, Some(self.reference.generation));
        assert_eq!(state.phase, Phase::Preparing);
        state
    }

    pub(crate) fn bind(&self, held: &mut TurnAccess<'_>) -> Result<CageBinding, Error> {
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
                assert_eq!(state.bindings, 1);
                state.phase = Phase::Open;
                Some(CageOwner(self.reference))
            }
        }
    }

    /// The candidate has no public handles, receives or supplied segments.
    /// A failed joint binding has already returned its private position.
    pub(crate) fn cancel(self, held: &mut TurnAccess<'_>) {
        if let CageTarget::Fresh(_) = self.target {
            let state = self.private(held);
            assert_eq!(state.bindings, 0);
            state.phase = Phase::Vacant;
        }
        drop(self.retention);
    }
}
