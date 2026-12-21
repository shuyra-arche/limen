//! Source-local registration and retention for completion observations.

use super::super::{Error, PoolState, Record, UnitId};
use super::Positions;
use crate::{
    basis::{
        pend::{RegisteredUse, Registration},
        sign::Member,
    },
    utils::{identity::treaty::Slot, index::slots::Supply},
};

/// The original Unit retains this Tock member and its INSPECT use.
pub struct Observation {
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

/// Prepaid completion observation capacity for one Unit record. Each entry
/// remains with this storage until its original Tock and Pend use settle.
pub type ObserverStorage<const N: usize> = Supply<Observation, N>;

impl<B, M> Record<B, M> {
    /// Replace the single inline position before pool establishment. A used
    /// record or invalid replacement leaves the supply with its caller.
    pub fn supply_observers<const N: usize>(
        &mut self,
        storage: &'static mut ObserverStorage<N>,
    ) -> Result<(), &'static mut ObserverStorage<N>> {
        if N == 0
            || Slot::new(N - 1).is_none()
            || !self.entry.unused()
            || !matches!(self.prepaid.inspection.observers, Positions::Inline { .. })
            || !self.prepaid.inspection.observers.is_empty()
        {
            return Err(storage);
        }
        self.prepaid.inspection.observers = Positions::Supplied(storage.slots());
        Ok(())
    }
}

impl<B: 'static, M: 'static, S> PoolState<B, M, S> {
    pub(crate) fn prepare_observation(&mut self, unit: UnitId) -> Result<Slot, Error> {
        self.prepaid(unit)?
            .inspection
            .observers
            .vacant()
            .ok_or(Error::Capacity)
    }

    pub(crate) fn install_observation(
        &mut self,
        unit: UnitId,
        slot: Slot,
        observation: Observation,
    ) {
        let observers = &mut self
            .prepaid(unit)
            .expect("original protected Unit")
            .inspection
            .observers;
        observers.insert(slot, observation);
    }

    pub(crate) fn unit_observation(
        &mut self,
        unit: UnitId,
        slot: Slot,
        member: Member,
    ) -> Result<ObservationLocator, Error> {
        self.prepaid(unit)?
            .inspection
            .observers
            .at(slot)
            .filter(|original| original.member == member)
            .map(Observation::locator)
            .ok_or(Error::Gone)
    }

    pub(crate) fn remove_observation(
        &mut self,
        unit: UnitId,
        slot: Slot,
        original: ObservationLocator,
    ) -> RegisteredUse {
        assert!(self.unit_observation(unit, slot, original.member) == Ok(original));
        self.prepaid(unit)
            .expect("retained observed Unit")
            .inspection
            .observers
            .remove(slot)
            .grant
    }
}
