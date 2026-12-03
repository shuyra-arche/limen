//! Source-local registration and retention for completion observations.

use super::Record;
#[cfg(limen_target)]
use super::{Error, Records, UnitId};
use crate::{basis::sign::UnitObservation, metal::identity::treaty::Slot};
#[cfg(limen_target)]
use crate::basis::sign::UnitWaitId;

#[cfg_attr(not(limen_target), expect(dead_code, reason = "native observation settlement is not yet portable"))]
pub(super) enum Position {
    Vacant(Option<Slot>),
    Accepted(UnitObservation),
}

/// Prepaid completion observation capacity for one Unit record. Each entry
/// remains with this storage until its original Tock and Pend use settle.
pub struct ObserverStorage<const N: usize> {
    positions: [Position; N],
}

impl<const N: usize> ObserverStorage<N> {
    pub const fn new() -> Self {
        Self {
            positions: [const { Position::Vacant(None) }; N],
        }
    }
}

impl<const N: usize> Default for ObserverStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg_attr(not(limen_target), expect(dead_code, reason = "native observation settlement is not yet portable"))]
pub(super) enum Observers {
    Inline(Option<UnitObservation>),
    Supplied {
        positions: &'static mut [Position],
        free: Option<Slot>,
        retained: usize,
    },
}

impl<B, M> Record<B, M> {
    /// Replace the single inline position before pool establishment. A used
    /// record or invalid replacement leaves the supply with its caller.
    pub fn supply_observers<const N: usize>(
        &mut self,
        storage: &'static mut ObserverStorage<N>,
    ) -> Result<(), &'static mut ObserverStorage<N>> {
        if N == 0
            || Slot::new(N - 1).is_none()
            || self.generation.is_some()
            || !matches!(self.inspection.observers, Observers::Inline(None))
        {
            return Err(storage);
        }
        let mut free = None;
        for (index, position) in storage.positions.iter_mut().enumerate().rev() {
            *position = Position::Vacant(free);
            free = Slot::new(index);
        }
        self.inspection.observers = Observers::Supplied {
            positions: &mut storage.positions,
            free,
            retained: 0,
        };
        Ok(())
    }
}

impl Observers {
    pub(super) fn retained(&self) -> bool {
        match self {
            Self::Inline(slot) => slot.is_some(),
            Self::Supplied { retained, .. } => *retained != 0,
        }
    }
}

#[cfg(limen_target)]
impl<B: 'static, M: 'static, S> Records<B, M, S> {
    pub(crate) fn prepare_observation(&mut self, unit: UnitId) -> Result<Slot, Error> {
        match &self.record(unit)?.inspection.observers {
            Observers::Inline(None) => Ok(Slot::new(0).expect("inline position")),
            Observers::Inline(Some(_)) => Err(Error::Capacity),
            Observers::Supplied { free, .. } => free.ok_or(Error::Capacity),
        }
    }

    pub(crate) fn install_observation(&mut self, unit: UnitId, observation: UnitObservation) {
        let slot = observation.wait.position();
        let observers = &mut self
            .record(unit)
            .expect("original protected Unit")
            .inspection
            .observers;
        match observers {
            Observers::Inline(position) => {
                assert!(slot.index() == 0 && position.is_none());
                *position = Some(observation);
            }
            Observers::Supplied {
                positions,
                free,
                retained,
            } => {
                assert_eq!(*free, Some(slot));
                let Position::Vacant(next) = positions[slot.index()] else {
                    unreachable!("prepaid position")
                };
                *free = next;
                positions[slot.index()] = Position::Accepted(observation);
                *retained += 1;
            }
        }
    }

    pub(crate) fn unit_observation(
        &mut self,
        unit: UnitId,
        wait: UnitWaitId,
    ) -> Result<UnitObservation, Error> {
        let index = wait.position().index();
        let observation = match &self.record(unit)?.inspection.observers {
            Observers::Inline(original) if index == 0 => *original,
            Observers::Supplied { positions, .. } => match positions.get(index) {
                Some(Position::Accepted(original)) => Some(*original),
                _ => None,
            },
            _ => None,
        };
        observation
            .filter(|original| original.wait == wait)
            .ok_or(Error::Gone)
    }

    pub(crate) fn remove_observation(&mut self, unit: UnitId, original: UnitObservation) {
        assert!(self.unit_observation(unit, original.wait) == Ok(original));
        let slot = original.wait.position();
        match &mut self
            .record(unit)
            .expect("retained observed Unit")
            .inspection
            .observers
        {
            Observers::Inline(position) => *position = None,
            Observers::Supplied {
                positions,
                free,
                retained,
            } => {
                positions[slot.index()] = Position::Vacant(free.replace(slot));
                *retained -= 1;
            }
        }
    }
}
