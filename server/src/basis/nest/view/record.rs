//! The original View state and its single native revision lifecycle.
use super::{EffectPosition, Protection, RevisionAccess};
use crate::basis::cell::{AdoptedUse, Rights, UseConsumer, UseId};
use crate::basis::nest::{
    DeckId, MemoId, NestId, Placement, ProtectCompletion, ProtectId, Qualification, ViewRetirement,
};
use crate::basis::pend::{RegisteredUse, UseTarget};
use crate::utils::identity::treaty::{Key, Slot};
use limen_treaty::model::NestRange;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewPhase {
    Installing,
    Active,
    Protecting,
    Removing,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ViewProgress {
    /// This revision had a synchronized native effect and open continuous
    /// gates at the joint check. Subsequent use has its own admission contract.
    Active,
    Pending,
    Removed,
}

/// The pending protection owns its material until commit or final withdrawal.
/// Changing phase alone must not discard this obligation.
pub(super) enum ViewStage<Target> {
    Installing,
    Active,
    Protecting(Target),
    Removing(Option<Target>),
}

impl<Target> ViewStage<Target> {
    pub(super) fn phase(&self) -> ViewPhase {
        match self {
            Self::Installing => ViewPhase::Installing,
            Self::Active => ViewPhase::Active,
            Self::Protecting(_) => ViewPhase::Protecting,
            Self::Removing(_) => ViewPhase::Removing,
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

    /// True exactly once, so the original Memo's K decreases once.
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

/// One independently identified View between the exact endpoints.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewId {
    pub(super) mapping: MemoId,
    pub(super) context: DeckId,
    pub(super) position: Key<()>,
}

impl ViewId {
    pub fn mapping(self) -> MemoId {
        self.mapping
    }
    pub fn context(self) -> DeckId {
        self.context
    }
    pub(super) fn accepts_target(nest: NestId, target: UseTarget) -> bool {
        nest.use_identity::<Self>(target).is_some()
    }
    pub(crate) fn target(self) -> UseTarget {
        NestId::use_target::<Self>(Key::new(
            self.mapping.nest(),
            self.position.slot(),
            self.position.generation(),
        ))
    }

    pub fn consumer(self) -> UseConsumer {
        UseConsumer(self.target())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewObservation {
    pub placement: Placement,
    pub range: NestRange,
    pub rights: Rights,
    pub access: UseId,
    pub revision: u64,
    pub target: Option<(u64, Rights)>,
    pub target_access: Option<UseId>,
    pub phase: ViewPhase,
}

/// Outcome of the infallible handoff of the original native preparation.
/// Internal installation may still need native work; idle external and
/// fixed providers can already have a completed effect.
pub(crate) enum Installation {
    Pending,
    Complete,
}

pub(crate) struct View {
    pub(super) current: RevisionAccess,
    pub(super) stage: ViewStage<Protection>,
    pub(super) retirement: Option<&'static ViewRetirement>,
    pub(super) authorization: Option<RegisteredUse>,
    pub(super) qualification: &'static Qualification,
    // The owning Context supplies the custody position and the View supplies the generation.
    pub(super) effect: EffectPosition,
}

impl View {
    pub(super) fn installing(
        rights: Rights,
        access: AdoptedUse,
        authorization: Option<RegisteredUse>,
        effect: EffectPosition,
        qualification: &'static Qualification,
    ) -> Self {
        Self {
            current: RevisionAccess {
                rights,
                access,
                revision: 1,
            },
            authorization,
            effect,
            qualification,
            stage: ViewStage::Installing,
            retirement: None,
        }
    }

    pub(crate) fn phase(&self) -> ViewPhase {
        self.stage.phase()
    }

    pub(super) fn activate(&mut self) {
        self.stage.activate();
    }

    pub(super) fn target(&self) -> Option<&Protection> {
        self.stage.target()
    }

    pub(super) fn begin_protection(&mut self, target: Protection) {
        self.stage.begin_protection(target);
    }

    pub(super) fn complete_protection(&mut self) -> Protection {
        self.stage.complete_protection()
    }

    pub(crate) fn revision(&self) -> u64 {
        self.current.revision
    }

    pub(crate) fn rights(&self) -> Rights {
        self.current.rights
    }

    pub(crate) fn effect_position(&self) -> EffectPosition {
        self.effect
    }

    pub(crate) fn effect_slot(&self) -> Option<Slot> {
        self.effect.local
    }

    pub(super) fn protect_completion(
        &self,
        id: ViewId,
    ) -> Option<(ProtectId, &'static ProtectCompletion)> {
        let target = self.target()?;
        Some((
            ProtectId {
                projection: id,
                revision: target.revision,
            },
            target.completion?,
        ))
    }
}

impl View {
    pub(super) fn observation(&self, placement: Placement, range: NestRange) -> ViewObservation {
        ViewObservation {
            placement,
            range,
            rights: self.current.rights,
            access: self.current.access.id(),
            revision: self.current.revision,
            target: self.target().map(|target| (target.revision, target.rights)),
            target_access: self
                .target()
                .and_then(|target| target.replacement().map(AdoptedUse::id)),
            phase: self.phase(),
        }
    }
}
