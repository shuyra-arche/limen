//! Original completion wait and its exact receiving target.

use core::ptr;

use super::{UnitWaitId, UnitWaitOutcome};
use crate::metal::{
    identity::treaty::{Generation, Slot},
    sync::treaty::TurnLock,
};

/// Independently supplied Sign storage. Its single accepted wait keeps a
/// stable identity across executor departure, revocation, and settlement.
pub struct CompletionWait<Target> {
    pub(crate) state: TurnLock<UnitTock<Target>>,
}

impl<Target> CompletionWait<Target> {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(UnitTock {
                generation: None,
                active: None,
            }),
        }
    }
}

impl<Target> Default for CompletionWait<Target> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct UnitTock<Target> {
    generation: Option<Generation>,
    active: Option<Accepted<Target>>,
}

struct Accepted<Target> {
    position: Slot,
    target: Target,
    winner: Option<UnitWaitOutcome>,
}

impl<Target: Copy> UnitTock<Target> {
    pub(crate) fn prepare(&self, position: Slot) -> Option<UnitWaitId> {
        if self.active.is_some() {
            return None;
        }
        Some(UnitWaitId {
            owner: ptr::from_ref(self).addr(),
            position,
            generation: Generation::next(self.generation)?,
        })
    }

    pub(crate) fn arm(&mut self, id: UnitWaitId, target: Target) {
        assert_eq!(self.prepare(id.position), Some(id));
        self.generation = Some(id.generation);
        self.active = Some(Accepted {
            position: id.position,
            target,
            winner: None,
        });
    }

    pub(crate) fn current(&self) -> Option<UnitWaitId> {
        Some(UnitWaitId {
            owner: ptr::from_ref(self).addr(),
            position: self.active.as_ref()?.position,
            generation: self.generation.expect("armed Tock generation"),
        })
    }

    pub(crate) fn original(&self, id: UnitWaitId) -> Option<(Target, Option<UnitWaitOutcome>)> {
        let active = self.active.as_ref()?;
        (self.current() == Some(id)).then_some((active.target, active.winner))
    }

    pub(crate) fn resolve(
        &mut self,
        id: UnitWaitId,
        candidate: UnitWaitOutcome,
    ) -> UnitWaitOutcome {
        assert!(self.original(id).is_some());
        *self
            .active
            .as_mut()
            .expect("accepted Unit observation")
            .winner
            .get_or_insert(candidate)
    }

    pub(crate) fn retire(&mut self, id: UnitWaitId) {
        assert!(matches!(self.original(id), Some((_, Some(_)))));
        self.active = None;
    }
}
