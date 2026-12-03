//! One resident Sign Tock for a direct observation of Unit completion.

use core::ptr;

use crate::{
    basis::{
        pend::{Registration, UseTarget},
        room::Occupancy,
    },
    metal::{
        identity::treaty::{Generation, Slot},
        sync::treaty::TurnLock,
    },
};

/// Event permits a fresh INSPECT query. The terminal result remains owned by
/// the observed Unit and requires independent live authority on every query.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitWaitOutcome {
    Event,
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct UnitWaitId {
    owner: usize,
    position: Slot,
    generation: Generation,
}

impl UnitWaitId {
    pub(crate) fn position(self) -> Slot {
        self.position
    }

    pub(crate) fn use_target(self) -> UseTarget {
        UseTarget::new::<Self>(
            self.owner,
            Generation::FIRST,
            self.position,
            self.generation,
        )
    }
}

/// The observed Unit owns this registration and retains its exact metadata
/// until the accepting observation and its Pend use are settled together.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct UnitObservation {
    pub(crate) wait: UnitWaitId,
    pub(crate) grant: Registration,
}

/// Independently supplied Sign storage. Its single accepted wait keeps a
/// stable identity across executor departure, revocation, and settlement.
pub struct UnitWait {
    pub(crate) state: TurnLock<UnitTock>,
}

impl UnitWait {
    pub const fn new() -> Self {
        Self {
            state: TurnLock::new(UnitTock {
                generation: None,
                active: None,
            }),
        }
    }
}

impl Default for UnitWait {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct UnitTock {
    generation: Option<Generation>,
    active: Option<Accepted>,
}

struct Accepted {
    position: Slot,
    target: Occupancy,
    winner: Option<UnitWaitOutcome>,
}

impl UnitTock {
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

    pub(crate) fn arm(&mut self, id: UnitWaitId, target: Occupancy) {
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

    pub(crate) fn original(&self, id: UnitWaitId) -> Option<(Occupancy, Option<UnitWaitOutcome>)> {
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
