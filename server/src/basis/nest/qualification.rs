//! Shared admission gate of one permanent source authorization scope.

use core::{num::NonZeroUsize, ptr};

use crate::utils::sync::treaty::TurnLock;
use crate::utils::sync::treaty::{TurnAccess, TurnPlan};

use super::{Error, identity::QualificationId};

/// The trusted issuer supplies one permanent position per authorization scope.
/// Sources and the issuer keep the same position for its entire lifetime.
pub struct Qualification {
    open: TurnLock<bool>,
}

impl Qualification {
    pub const fn new() -> Self {
        Self {
            open: TurnLock::new(true),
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
        Ok(self.open.acquire(|open| *open = false)?)
    }

    pub(crate) fn while_open<R>(
        &self,
        action: impl FnOnce() -> Result<R, Error>,
    ) -> Result<R, Error> {
        self.open.acquire(|open| {
            if !*open {
                return Err(Error::Shut);
            }
            action()
        })?
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.open)
            .map(|_| ())
            .map_err(|_| Error::Capacity)
    }

    pub(crate) fn is_open(&self, held: &mut TurnAccess<'_>) -> bool {
        *held.access(&self.open).expect("planned qualification")
    }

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
