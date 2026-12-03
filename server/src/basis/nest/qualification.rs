//! Shared admission gate of one permanent source authorization scope.

use core::{num::NonZeroUsize, ptr};

use crate::metal::sync::treaty::TurnLock;
#[cfg(any(limen_target, test))]
use crate::metal::sync::treaty::{TurnAccess, TurnPlan};

use super::{Error, identity::QualificationId};

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Open,
    Closing,
}

/// The trusted issuer supplies one permanent position per authorization scope.
/// Sources and the issuer keep the same position for its entire lifetime.
pub struct Qualification {
    state: TurnLock<Phase>,
}

impl Qualification {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(Phase::Open),
        }
    }

    pub fn id(&'static self) -> QualificationId {
        let address =
            NonZeroUsize::new(ptr::from_ref(self).addr()).expect("resident qualification");
        QualificationId(address)
    }

    /// Close admission for all sources of this scope. Their outstanding
    /// effects retain their original settlement responsibilities.
    pub fn close(&'static self) -> Result<(), Error> {
        Ok(self.state.acquire(|phase| *phase = Phase::Closing)?)
    }

    #[cfg(any(limen_target, test))]
    pub(crate) fn while_open<R>(
        &self,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.state.acquire(|phase| {
            if *phase != Phase::Open {
                return Err(Error::Shut);
            }
            action()
        })?
    }

    #[cfg(any(limen_target, test))]
    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.state)
            .map(|_| ())
            .map_err(|_| Error::Capacity)
    }

    #[cfg(any(limen_target, test))]
    pub(crate) fn is_open(&self, held: &mut TurnAccess<'_>) -> bool {
        *held.access(&self.state).expect("planned qualification") == Phase::Open
    }

    #[cfg(any(limen_target, test))]
    pub(crate) fn check_open(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if self.is_open(held) {
            Ok(())
        } else {
            Err(Error::Shut)
        }
    }
}

impl Default for Qualification {
    fn default() -> Self {
        Self::new()
    }
}
