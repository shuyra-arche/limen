//! The actual resident Unit slots and their independent material supply.
use super::{
    Custody, End, Error, Execution, KernelProfile, Record, RecordState, Scope, Unit, UnitId,
};
use crate::utils::{identity::treaty::Slot, sync::treaty::TurnLock};
use core::num::NonZeroU64;

/// One protected owner of the resident records and their actual material supply.
pub struct Pool<Binding: 'static, Material: 'static, Supply> {
    pub(crate) state: TurnLock<PoolState<Binding, Material, Supply>>,
    pub(crate) profile: KernelProfile,
    pub(crate) scope: Scope,
}

impl<Binding: 'static, Material: 'static, Supply> Pool<Binding, Material, Supply> {
    pub(crate) fn new(state: PoolState<Binding, Material, Supply>, profile: KernelProfile) -> Self {
        let scope = state.scope();
        Self {
            state: TurnLock::new(state),
            profile,
            scope,
        }
    }

    pub fn profile(&self) -> KernelProfile {
        self.profile
    }
}

/// Private preparation owns the exact candidate and original claimed material.
#[must_use]
pub(crate) struct Reservation<Material> {
    pub(crate) id: UnitId,
    pub(super) material: Material,
}

pub(crate) struct PoolState<Binding: 'static, Material: 'static, Supply> {
    pub(super) scope: Scope,
    pub(super) records: &'static mut [Record<Binding, Material>],
    free: Option<Slot>,
    retired: usize,
    pub(super) supply: Supply,
}

impl<Binding: 'static, Material: 'static, Supply> PoolState<Binding, Material, Supply> {
    pub(crate) fn accepts(records: &[Record<Binding, Material>]) -> bool {
        !records.is_empty()
            && Slot::new(records.len() - 1).is_some()
            && records.iter().all(|record| {
                record.generation.is_none() && matches!(record.state, RecordState::Vacant(None))
            })
    }

    pub(super) fn initialize(
        supply: Supply,
        records: &'static mut [Record<Binding, Material>],
    ) -> Self {
        assert!(Self::accepts(records));
        let scope = Scope(records.as_ptr().addr());
        let mut free = None;
        for (index, record) in records.iter_mut().enumerate().rev() {
            record.state = RecordState::Vacant(free);
            free = Slot::new(index);
        }
        Self {
            scope,
            records,
            free,
            retired: 0,
            supply,
        }
    }

    pub(crate) fn scope(&self) -> Scope {
        self.scope
    }

    pub(crate) fn vacant(&self) -> Result<UnitId, Error> {
        let slot = self.free.ok_or_else(|| {
            if self.retired == self.records.len() {
                Error::IdentityExhausted
            } else {
                Error::Capacity
            }
        })?;
        let record = &self.records[slot.index()];
        assert!(matches!(record.state, RecordState::Vacant(_)));
        let generation = match record.generation {
            Some(previous) => previous.checked_add(1).expect("free record can issue"),
            None => NonZeroU64::MIN,
        };
        Ok(UnitId {
            scope: self.scope,
            slot,
            generation,
        })
    }

    /// Claim actual material before consuming the private identity position.
    /// A failed claim leaves both the free position and its generation unchanged.
    pub(super) fn reserve_with(
        &mut self,
        claim: impl FnOnce(&mut Supply) -> Result<Material, Error>,
    ) -> Result<Reservation<Material>, Error> {
        let id = self.vacant()?;
        let RecordState::Vacant(next) = self.records[id.slot()].state else {
            unreachable!("validated free record");
        };
        let material = claim(&mut self.supply)?;
        self.free = next;
        let record = &mut self.records[id.slot()];
        record.generation = Some(id.generation);
        record.state = RecordState::Reserved;
        Ok(Reservation { id, material })
    }

    pub(super) fn cancel_with(
        &mut self,
        reservation: Reservation<Material>,
        restore: impl FnOnce(&mut Supply, Material),
    ) {
        let id = reservation.id;
        assert_eq!(id.scope, self.scope);
        let record = &mut self.records[id.slot()];
        assert!(matches!(record.state, RecordState::Reserved));
        assert_eq!(record.generation, Some(id.generation));
        // Private preparation consumes its generation even if never published.
        restore(&mut self.supply, reservation.material);
        self.release_slot(id);
    }

    /// Observe only the exact next free candidate or an original reservation.
    /// This does not grant publication authority or resolve a live Unit.
    pub(super) fn candidate(&self, id: UnitId) -> Result<&Record<Binding, Material>, Error> {
        if self.scope != id.scope {
            return Err(Error::Gone);
        }
        let record = self.records.get(id.slot()).ok_or(Error::Gone)?;
        let matches = match record.state {
            RecordState::Vacant(_) => self.vacant() == Ok(id),
            RecordState::Reserved => record.generation == Some(id.generation),
            _ => false,
        };
        if !matches {
            return Err(Error::Gone);
        }
        Ok(record)
    }

    fn exact(&mut self, id: UnitId) -> Result<&mut Record<Binding, Material>, Error> {
        if self.scope != id.scope {
            return Err(Error::Gone);
        }
        let record = self.records.get_mut(id.slot()).ok_or(Error::Gone)?;
        if record.generation != Some(id.generation) {
            return Err(Error::Gone);
        }
        Ok(record)
    }

    pub(super) fn unit(&mut self, id: UnitId) -> Result<&mut Unit<Binding, Material>, Error> {
        self.exact(id)?.unit()
    }

    pub(super) fn record(&mut self, id: UnitId) -> Result<&mut Record<Binding, Material>, Error> {
        let record = self.exact(id)?;
        record.unit()?;
        Ok(record)
    }

    /// Both the pool and a delegated custodian must qualify the same
    /// generation, terminal state and remaining obligations before reuse.
    pub(super) fn reap(&mut self, id: UnitId, custody: Custody) -> Result<End, Error> {
        let record = self.exact(id)?;
        let unit = record.unit()?;
        let Execution::Released(end) = unit.execution else {
            return Err(Error::NotEnded);
        };
        if unit.custody != custody {
            return Err(Error::Custody);
        }
        if !record.members.is_empty() {
            return Err(Error::MembersRemaining);
        }
        if record.inspection.retained() {
            return Err(Error::Inspected);
        }
        self.release_slot(id);
        Ok(end)
    }

    /// Return an already settled original slot. Cancel and Reap share the
    /// same generation-retirement rule; neither rolls a generation back.
    fn release_slot(&mut self, id: UnitId) {
        let record = &mut self.records[id.slot()];
        assert_eq!(record.generation, Some(id.generation));
        if id.generation.get() == u64::MAX {
            record.state = RecordState::Retired;
            self.retired += 1;
        } else {
            record.state = RecordState::Vacant(self.free);
            self.free = Some(id.slot);
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/record.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::room_units;
