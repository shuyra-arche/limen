//! Actual physical occupation, allocation identities and atomic conversion.

mod construction;
mod storage;

pub use construction::{AllocationConstruction, Cancellation};
pub use storage::MappedStorage;

use core::ptr;

use crate::metal::identity::treaty::{
    GenerationTable, Key, Reservation as SlotReservation, ReserveError,
};
use limen_treaty::model::PhysicalRange;

use super::{
    Allocator, AllowanceId, Error, RegionId, ReturnId,
    allowance::permit::{AllocationPermit, AllocationPermitSlot, InitialAccess},
    region::State,
    returns::{ReturnRecord, ReturnScope},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct AllocationScope(pub(super) RegionId);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AllocationId {
    pub(super) key: Key<AllocationScope>,
}

impl AllocationId {
    pub(super) fn region(self) -> RegionId {
        self.key.scope().0
    }
}

#[must_use]
pub struct Allocation {
    source: &'static Allocator,
    pub(super) id: AllocationId,
    pub(super) physical: PhysicalRange,
    initial_issuer: Option<&'static AllocationPermitSlot>,
}

impl Allocation {
    pub(super) fn issued(
        source: &'static Allocator,
        id: AllocationId,
        physical: PhysicalRange,
        initial_issuer: Option<&'static AllocationPermitSlot>,
    ) -> Self {
        Self {
            source,
            id,
            physical,
            initial_issuer,
        }
    }

    pub fn id(&self) -> AllocationId {
        self.id
    }

    pub fn region(&self) -> RegionId {
        self.id.region()
    }

    pub fn physical(&self) -> PhysicalRange {
        self.physical
    }

    /// Observe the exact original issuer's ceiling for first access.
    /// Publication must revalidate the live issuing holding.
    pub fn initial_access(&self) -> Option<InitialAccess> {
        self.initial_issuer
            .and_then(AllocationPermitSlot::initial_access)
    }

    pub(in crate::metal::memory::allocator) fn access_from(
        &self,
        permit: AllocationPermit,
    ) -> Result<InitialAccess, Error> {
        let issuer = self.initial_issuer.ok_or(Error::PermitLimit)?;
        if !ptr::eq(self.source, permit.source()) || !issuer.matches(permit.slot()) {
            return Err(Error::PermitOrigin);
        }
        issuer.initial_access().ok_or(Error::PermitLimit)
    }

    pub(super) fn source(&self) -> &'static Allocator {
        self.source
    }
}

#[derive(Clone, Copy)]
pub(super) enum Phase {
    Reserved(&'static AllocationConstruction),
    Issued,
    Returning,
}

#[derive(Clone, Copy)]
pub(super) struct AllocationRecord {
    pub(super) physical: PhysicalRange,
    pub(super) allowance: AllowanceId,
    pub(super) retirement: ReturnId,
    pub(super) phase: Phase,
}

impl State {
    pub(super) fn capacity(&self, count: usize) -> Result<(), Error> {
        let error = |reason, capacity| match reason {
            ReserveError::IdentityExhausted => Error::IdentityExhausted,
            _ => capacity,
        };
        self.allocations
            .check_reserve(count)
            .map_err(|e| error(e, Error::AllocationCapacity))?;
        self.returns
            .check_reserve(count)
            .map_err(|e| error(e, Error::ReturnCapacity))?;
        Ok(())
    }

    pub(super) fn record(
        &mut self,
        physical: PhysicalRange,
        allowance: AllowanceId,
        phase: Phase,
    ) -> AllocationId {
        // Every creation preflights both exact tables under this protection.
        let allocation = self
            .allocations
            .reserve()
            .expect("Allocation slot preflighted");
        let retirement = self.returns.reserve().expect("Return slot preflighted");
        self.publish_record(allocation, retirement, physical, allowance, phase)
    }

    pub(super) fn publish_record(
        &mut self,
        allocation: SlotReservation<AllocationScope>,
        retirement: SlotReservation<ReturnScope>,
        physical: PhysicalRange,
        allowance: AllowanceId,
        phase: Phase,
    ) -> AllocationId {
        let id = AllocationId {
            key: allocation.key(),
        };
        let return_id = ReturnId {
            key: retirement.key(),
        };
        self.returns
            .publish(retirement, ReturnRecord::Reserved(id))
            .unwrap_or_else(|_| unreachable!("new Return reservation"));
        self.allocations
            .publish(
                allocation,
                AllocationRecord {
                    physical,
                    allowance,
                    retirement: return_id,
                    phase,
                },
            )
            .unwrap_or_else(|_| unreachable!("new Allocation reservation"));
        id
    }

    pub(super) fn active(&self, allocation: &Allocation) -> Result<AllocationRecord, Error> {
        self.active_record(allocation.id, allocation.physical)
    }

    pub(super) fn active_record(
        &self,
        id: AllocationId,
        physical: PhysicalRange,
    ) -> Result<AllocationRecord, Error> {
        let record = *self.allocations.get(id.key).ok_or(Error::Stale)?;
        if record.physical != physical || !matches!(record.phase, Phase::Issued) {
            return Err(Error::Stale);
        }
        Ok(record)
    }

    pub(super) fn settle_reserved(&mut self, id: AllocationId, record: AllocationRecord) {
        remove(&mut self.returns, record.retirement.key);
        remove(&mut self.allocations, id.key);
    }
}

pub(super) fn remove<Scope: Copy + Eq, T: Copy>(
    table: &mut GenerationTable<'_, Scope, T>,
    key: Key<Scope>,
) {
    table.detach(key).expect("exact published identity");
    let (reclamation, _) = table.reclaim(key).expect("exact detached identity");
    table
        .release(reclamation)
        .unwrap_or_else(|_| unreachable!("exact reclamation"));
}
