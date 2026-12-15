//! Source-local registration and retention for completion observations.

use super::super::{Error, PoolState, Record, UnitId};
use crate::{
    basis::{
        pend::{RegisteredUse, Registration},
        sign::Member,
    },
    utils::identity::treaty::Slot,
};

/// The original Unit retains this Tock member and its INSPECT use.
pub(crate) struct Observation {
    pub(crate) member: Member,
    pub(crate) grant: RegisteredUse,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct ObservationLocator {
    pub(crate) member: Member,
    pub(crate) grant: Registration,
}

impl Observation {
    fn locator(&self) -> ObservationLocator {
        ObservationLocator {
            member: self.member,
            grant: self.grant.locator(),
        }
    }
}

pub(super) enum Position {
    Vacant(Option<Slot>),
    Accepted(Observation),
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

pub(super) enum Observers {
    Inline(Option<Observation>),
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

impl<B: 'static, M: 'static, S> PoolState<B, M, S> {
    pub(crate) fn prepare_observation(&mut self, unit: UnitId) -> Result<Slot, Error> {
        match &self.record(unit)?.inspection.observers {
            Observers::Inline(None) => Ok(Slot::new(0).expect("inline position")),
            Observers::Inline(Some(_)) => Err(Error::Capacity),
            Observers::Supplied { free, .. } => free.ok_or(Error::Capacity),
        }
    }

    pub(crate) fn install_observation(
        &mut self,
        unit: UnitId,
        slot: Slot,
        observation: Observation,
    ) {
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
        slot: Slot,
        member: Member,
    ) -> Result<ObservationLocator, Error> {
        let index = slot.index();
        let observation = match &self.record(unit)?.inspection.observers {
            Observers::Inline(original) if index == 0 => {
                original.as_ref().map(Observation::locator)
            }
            Observers::Supplied { positions, .. } => match positions.get(index) {
                Some(Position::Accepted(original)) => Some(original.locator()),
                _ => None,
            },
            _ => None,
        };
        observation
            .filter(|original| original.member == member)
            .ok_or(Error::Gone)
    }

    pub(crate) fn remove_observation(
        &mut self,
        unit: UnitId,
        slot: Slot,
        original: ObservationLocator,
    ) {
        assert!(self.unit_observation(unit, slot, original.member) == Ok(original));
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
