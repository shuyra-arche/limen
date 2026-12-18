//! The actual resident Unit slots and their independent material supply.
use super::{
    Custody, End, Error, Execution, KernelProfile, PrepaidStorage, Record, Scope, Unit, UnitId,
};
use crate::utils::{
    identity::treaty::{Entry, Prepaid, Reservation as Private, ReserveError, Row, Slot, Table},
    sync::treaty::TurnLock,
};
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
    pub(super) position: Private<Scope, NonZeroU64>,
    pub(super) material: Material,
}

impl<Material> Reservation<Material> {
    pub(crate) fn id(&self) -> UnitId {
        UnitId(self.position.key())
    }
}

impl<B, M> Row<NonZeroU64> for Record<B, M> {
    type Record = Unit<B, M>;
    fn entry(&self) -> &Entry<Self::Record, NonZeroU64> {
        &self.entry
    }
    fn entry_mut(&mut self) -> &mut Entry<Self::Record, NonZeroU64> {
        &mut self.entry
    }
}

impl<B, M> Prepaid for Record<B, M> {
    type Supply = PrepaidStorage;
    fn supply(&self) -> &PrepaidStorage {
        &self.prepaid
    }
    fn supply_mut(&mut self) -> &mut PrepaidStorage {
        &mut self.prepaid
    }
}

pub(crate) struct PoolState<Binding: 'static, Material: 'static, Supply> {
    pub(super) records: Table<Scope, &'static mut [Record<Binding, Material>], NonZeroU64>,
    pub(super) supply: Supply,
}

impl<Binding: 'static, Material: 'static, Supply> PoolState<Binding, Material, Supply> {
    pub(crate) fn accepts(records: &[Record<Binding, Material>]) -> bool {
        // The existing Unit slot namespace stays 32-bit. Its independent
        // generation uses the full 64-bit range.
        !records.is_empty()
            && Slot::new(records.len() - 1).is_some()
            && records.iter().all(|record| record.entry.unused())
    }

    pub(super) fn initialize(
        supply: Supply,
        records: &'static mut [Record<Binding, Material>],
    ) -> Self {
        assert!(!records.is_empty() && Slot::new(records.len() - 1).is_some());
        let scope = Scope(records.as_ptr().addr());
        Self {
            records: Table::from_rows(scope, records).expect("original Unit supply"),
            supply,
        }
    }

    pub(crate) fn scope(&self) -> Scope {
        self.records.scope()
    }

    pub(crate) fn vacant(&self) -> Result<UnitId, Error> {
        self.records
            .next_key()
            .map(UnitId)
            .map_err(|error| match error {
                ReserveError::IdentityExhausted => Error::IdentityExhausted,
                ReserveError::Capacity => Error::Capacity,
                ReserveError::OutputOccupied => unreachable!("single candidate"),
            })
    }

    /// Claim actual material before consuming the private identity position.
    /// A failed claim leaves both the free position and its generation unchanged.
    pub(super) fn reserve_with(
        &mut self,
        claim: impl FnOnce(&mut Supply) -> Result<Material, Error>,
    ) -> Result<Reservation<Material>, Error> {
        self.vacant()?;
        let material = claim(&mut self.supply)?;
        let position = self.records.reserve().expect("preflighted private Unit");
        Ok(Reservation { position, material })
    }

    pub(super) fn cancel_with(
        &mut self,
        reservation: Reservation<Material>,
        restore: impl FnOnce(&mut Supply, Material),
    ) {
        let original = self
            .records
            .cancel(reservation.position)
            .expect("private Unit");
        restore(&mut self.supply, reservation.material);
        self.records
            .release(original)
            .expect("returned private material");
    }

    pub(super) fn unit(&mut self, id: UnitId) -> Result<&mut Unit<Binding, Material>, Error> {
        self.records.get_mut(id.0).ok_or(Error::Gone)
    }

    pub(super) fn prepaid(&mut self, id: UnitId) -> Result<&mut PrepaidStorage, Error> {
        self.records.prepaid_mut(id.0).ok_or(Error::Gone)
    }

    /// Both the pool and a delegated custodian must qualify the same
    /// generation, terminal state and remaining obligations before reuse.
    pub(super) fn reap(&mut self, id: UnitId, custody: Custody) -> Result<End, Error> {
        let unit = self.unit(id)?;
        let Execution::Released(end) = unit.execution else {
            return Err(Error::NotEnded);
        };
        if unit.custody != custody {
            return Err(Error::Custody);
        }
        let record = self.prepaid(id)?;
        if !record.members.is_empty() {
            return Err(Error::MembersRemaining);
        }
        if record.inspection.retained() {
            return Err(Error::Inspected);
        }
        self.records.remove_settled(id.0).expect("settled Unit");
        Ok(end)
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/record.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::room_units;
