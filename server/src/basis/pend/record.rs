//! The shared authorization admission gate and holding ledger.

use core::num::NonZeroUsize;

use super::Error;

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

    #[cfg(any(limen_cooperative, test))]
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
