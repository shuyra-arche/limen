//! Outstanding work of the exclusively paired comparator and CPU Interface.
//! This projection never grants authority to finish a claim.

use super::State;
use crate::interrupt::gic::reception::{Failure, State as Reception};
use metal::interrupt::treaty::TimerEffect;

impl State {
    pub(super) fn effect(self) -> Option<TimerEffect> {
        match self {
            Self::Programming {
                previous,
                requested,
            } => Some(TimerEffect::Programming {
                previous,
                requested,
            }),
            Self::Masking(_) => Some(TimerEffect::Clearing),
            Self::Idle | Self::Armed(_) => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Pending {
    Comparator(TimerEffect),
    Receiver,
}

impl Pending {
    pub(super) fn resolve(timer: State, receiver: Reception) -> Result<Option<Self>, Failure> {
        match (timer, receiver) {
            (state, Reception::Empty) => Ok(state.effect().map(Self::Comparator)),
            (State::Masking(_), _) => Ok(Some(Self::Comparator(TimerEffect::Clearing))),
            // The comparator has stopped. Only the original receiver may
            // complete the PPI, including an outstanding split deactivation.
            (State::Idle, _) => Ok(Some(Self::Receiver)),
            (State::Armed(_) | State::Programming { .. }, _) => Err(Failure::Busy),
        }
    }

    pub(super) fn effect(self) -> TimerEffect {
        match self {
            Self::Comparator(effect) => effect,
            Self::Receiver => TimerEffect::Clearing,
        }
    }
}

#[cfg(test)]
#[path = "../../../../tests/interrupt/internal/timer/recovery.rs"]
mod tests;
