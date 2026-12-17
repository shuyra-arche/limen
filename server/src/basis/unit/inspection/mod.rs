//! Resident result-retention capacity, independent of founding grants and waits.

mod observation;

pub use observation::ObserverStorage;
pub(crate) use observation::{Observation, ObservationLocator};

use super::{Error, Pool, PoolState, Record, RecordState, UnitId, UnitPermit};
use crate::{
    basis::pend::{HoldingAccess, WeakGrant},
    utils::{
        identity::treaty::Slot,
        index::slots::{Entry, Slots},
    },
};

const INLINE_GRANTS: usize = 4;

/// Prepaid INSPECT branch capacity for one Unit record, reused across its
/// generations. Sharing and transferring a holding use its existing position;
/// a derived INSPECT branch consumes its own position.
pub struct InspectionStorage<const N: usize> {
    positions: [Entry<WeakGrant<UnitPermit>>; N],
}

impl<const N: usize> InspectionStorage<N> {
    pub const fn new() -> Self {
        Self {
            positions: [const { Entry::EMPTY }; N],
        }
    }
}

impl<const N: usize> Default for InspectionStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// INSPECT keeps its first-free inline order. A supplied bank has an
/// independent free chain and tracks capacity without scanning its entries.
enum Positions<T: 'static, const N: usize> {
    Inline { entries: [Option<T>; N] },
    Supplied { bank: Slots<T>, available: usize },
}

impl<T, const N: usize> Positions<T, N> {
    const fn inline() -> Self {
        const { assert!(N > 0 && N <= u32::MAX as usize) };
        Self::Inline {
            entries: [const { None }; N],
        }
    }

    const fn supplied(entries: &'static mut [Entry<T>]) -> Self {
        let available = entries.len();
        Self::Supplied {
            bank: Slots::new(entries),
            available,
        }
    }

    fn capacity(&self) -> usize {
        match self {
            Self::Inline { .. } => N,
            Self::Supplied { bank, .. } => bank.capacity(),
        }
    }

    fn available(&self) -> usize {
        match self {
            Self::Inline { entries } => entries.iter().filter(|value| value.is_none()).count(),
            Self::Supplied { available, .. } => *available,
        }
    }

    fn is_empty(&self) -> bool {
        self.capacity() == self.available()
    }

    fn vacant(&self) -> Option<Slot> {
        match self {
            Self::Inline { entries } => {
                entries.iter().position(Option::is_none).and_then(Slot::new)
            }
            Self::Supplied { bank, .. } => bank.vacant(),
        }
    }

    fn at(&self, slot: Slot) -> Option<&T> {
        match self {
            Self::Inline { entries } => entries.get(slot.index())?.as_ref(),
            Self::Supplied { bank, .. } => bank.at(slot),
        }
    }

    fn insert(&mut self, slot: Slot, value: T) {
        match self {
            Self::Inline { entries } => {
                assert!(entries[slot.index()].replace(value).is_none());
            }
            Self::Supplied { bank, available } => {
                bank.insert(slot, value);
                *available -= 1;
            }
        }
    }

    fn remove(&mut self, slot: Slot) -> T {
        match self {
            Self::Inline { entries } => entries[slot.index()]
                .take()
                .expect("original inline position"),
            Self::Supplied { bank, available } => {
                let value = bank.remove(slot);
                *available += 1;
                value
            }
        }
    }
}

/// External INSPECT branches and accepted observations have independent
/// capacity and lifetimes. Either can retain the original completion record.
pub(super) struct Inspection {
    grants: Positions<WeakGrant<UnitPermit>, INLINE_GRANTS>,
    observers: Positions<Observation, 1>,
}

impl Inspection {
    pub(super) const EMPTY: Self = Self {
        grants: Positions::inline(),
        observers: Positions::inline(),
    };

    pub(super) fn available(&self) -> usize {
        self.grants.available()
    }

    pub(super) fn retained(&self) -> bool {
        !self.observers.is_empty() || !self.grants.is_empty()
    }

    pub(super) fn track(&mut self, holding: HoldingAccess<UnitPermit>) {
        let slot = self.grants.vacant().expect("prepaid INSPECT branch");
        self.grants.insert(slot, WeakGrant::new(holding));
    }
}

impl<B, M> Record<B, M> {
    /// Replace the four inline positions before establishment. A rejected
    /// supply remains with the caller. Observation and member quotas are
    /// unchanged; founding grants must fit this record's actual capacity.
    pub fn supply_inspection<const N: usize>(
        &mut self,
        storage: &'static mut InspectionStorage<N>,
    ) -> Result<(), &'static mut InspectionStorage<N>> {
        if N == 0
            || Slot::new(N - 1).is_none()
            || self.generation.is_some()
            || !matches!(self.state, RecordState::Vacant(None))
            || !matches!(self.inspection.grants, Positions::Inline { .. })
            || !self.inspection.grants.is_empty()
        {
            return Err(storage);
        }
        self.inspection.grants = Positions::supplied(&mut storage.positions);
        Ok(())
    }
}

impl<B: 'static, M: 'static, S> PoolState<B, M, S> {
    /// A private candidate is not a live Unit. The record owner checks
    /// either the next free identity or the already consumed reservation.
    pub(crate) fn check_initial_inspect(
        &self,
        candidate: UnitId,
        required: usize,
    ) -> Result<(), Error> {
        if self.candidate(candidate)?.inspection.available() < required {
            return Err(Error::Capacity);
        }
        Ok(())
    }
}

impl<B: 'static, M: 'static, S> Pool<B, M, S> {
    /// Sweep this record's supplied capacity for terminal INSPECT branches.
    /// Each position is sampled under the Unit Turn, checked under its Pend
    /// ancestry and removed only after matching the original position again.
    /// Temporary space stays constant regardless of the supplied quota.
    pub fn collect_inspect(&self, unit: UnitId) -> Result<(), Error> {
        let capacity = self
            .state
            .acquire(|units| Ok::<_, Error>(units.record(unit)?.inspection.grants.capacity()))??;
        for index in 0..capacity {
            let slot = Slot::new(index).expect("original inspection capacity");
            let original = self.state.acquire(|units| {
                Ok::<_, Error>(units.record(unit)?.inspection.grants.at(slot).copied())
            })??;
            let Some(original) = original else { continue };
            if original.retains().map_err(Error::Inspection)? {
                continue;
            }
            self.state.acquire(|units| {
                let grants = &mut units.record(unit)?.inspection.grants;
                if grants.at(slot) == Some(&original) {
                    grants.remove(slot);
                }
                Ok::<_, Error>(())
            })??;
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/unit/inspection_positions.rs"]
mod tests;
