//! Logical projection transitions and Mapping retirement accounting.
//! Provider admission and receipts remain the responsibility of the owning Turn.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionPhase {
    Installing,
    Active,
    Protecting,
    Removing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectionProgress {
    /// This revision had a synchronized native effect and open continuous
    /// gates at the joint check. Subsequent use has its own admission contract.
    Active,
    Pending,
    Removed,
}

/// The pending protection owns its material until commit or final withdrawal.
/// Changing phase alone must not discard this obligation.
#[cfg(any(limen_target, test))]
pub(super) enum ProjectionStage<Target> {
    Installing,
    Active,
    Protecting(Target),
    Removing(Option<Target>),
}

#[cfg(any(limen_target, test))]
impl<Target> ProjectionStage<Target> {
    pub(super) fn phase(&self) -> ProjectionPhase {
        match self {
            Self::Installing => ProjectionPhase::Installing,
            Self::Active => ProjectionPhase::Active,
            Self::Protecting(_) => ProjectionPhase::Protecting,
            Self::Removing(_) => ProjectionPhase::Removing,
        }
    }

    pub(super) fn activate(&mut self) {
        assert!(matches!(self, Self::Installing));
        *self = Self::Active;
    }

    pub(super) fn target(&self) -> Option<&Target> {
        match self {
            Self::Protecting(target) | Self::Removing(Some(target)) => Some(target),
            _ => None,
        }
    }

    pub(super) fn begin_protection(&mut self, target: Target) {
        assert!(matches!(self, Self::Active));
        *self = Self::Protecting(target);
    }

    pub(super) fn complete_protection(&mut self) -> Target {
        assert!(
            matches!(self, Self::Protecting(_)),
            "preflighted protection"
        );
        let Self::Protecting(target) = core::mem::replace(self, Self::Active) else {
            unreachable!("preflighted protection")
        };
        target
    }

    /// True exactly once, so the original Mapping's K decreases once.
    pub(super) fn remove(&mut self) -> bool {
        if matches!(self, Self::Removing(_)) {
            return false;
        }
        let stage = core::mem::replace(self, Self::Removing(None));
        if let Self::Protecting(target) = stage {
            *self = Self::Removing(Some(target));
        }
        true
    }
}

/// K counts views outside Removing; R counts every unsettled view.
/// Explicit closure is independent: a closed Mapping may still have K > 0.
#[cfg(any(limen_target, test))]
pub(super) struct MappingViews {
    explicitly_closed: bool,
    not_removing: usize,
    retained: usize,
}

#[cfg(any(limen_target, test))]
impl MappingViews {
    pub(super) const fn new() -> Self {
        Self {
            explicitly_closed: false,
            not_removing: 0,
            retained: 0,
        }
    }

    pub(super) fn counts(&self) -> (usize, usize) {
        (self.not_removing, self.retained)
    }

    pub(super) fn closed(&self) -> bool {
        self.explicitly_closed
    }

    pub(super) fn close(&mut self) {
        self.explicitly_closed = true;
    }

    pub(super) fn retain(&mut self) {
        self.not_removing += 1;
        self.retained += 1;
    }

    pub(super) fn begin_removal(&mut self) {
        assert!(self.not_removing > 0 && self.not_removing <= self.retained);
        self.not_removing -= 1;
    }

    pub(super) fn settle(&mut self) {
        assert!(
            self.retained > self.not_removing,
            "an original Removing view"
        );
        self.retained -= 1;
    }

    pub(super) fn admits_project(&self) -> bool {
        !self.explicitly_closed && self.not_removing != 0
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/lifecycle.rs"]
mod tests;
