//! Resident result-retention capacity, independent of founding grants and waits.

mod observation;

pub use observation::ObserverStorage;
use observation::Observers;
pub(crate) use observation::{Observation, ObservationLocator};

use super::{Error, Pool, PoolState, Record, RecordState, UnitId, UnitPermit};
use crate::{
    basis::pend::{HoldingAccess, WeakGrant},
    utils::identity::treaty::Slot,
};

const INLINE_GRANTS: usize = 4;

enum Position {
    Free(Option<Slot>),
    Grant(WeakGrant<UnitPermit>),
}

/// Prepaid INSPECT branch capacity for one Unit record, reused across its
/// generations. Sharing and transferring a holding use its existing position;
/// a derived INSPECT branch consumes its own position.
pub struct InspectionStorage<const N: usize> {
    positions: [Position; N],
}

impl<const N: usize> InspectionStorage<N> {
    pub const fn new() -> Self {
        Self {
            positions: [const { Position::Free(None) }; N],
        }
    }
}

impl<const N: usize> Default for InspectionStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

enum Grants {
    Inline([Option<WeakGrant<UnitPermit>>; INLINE_GRANTS]),
    Supplied {
        positions: &'static mut [Position],
        free: Option<Slot>,
        available: usize,
    },
}

/// External INSPECT branches and accepted observations have independent
/// capacity and lifetimes. Either can retain the original completion record.
pub(super) struct Inspection {
    grants: Grants,
    observers: Observers,
}

impl Inspection {
    pub(super) const EMPTY: Self = Self {
        grants: Grants::Inline([None; INLINE_GRANTS]),
        observers: Observers::Inline(None),
    };

    fn capacity(&self) -> usize {
        match &self.grants {
            Grants::Inline(grants) => grants.len(),
            Grants::Supplied { positions, .. } => positions.len(),
        }
    }

    pub(super) fn available(&self) -> usize {
        match &self.grants {
            Grants::Inline(grants) => grants.iter().filter(|grant| grant.is_none()).count(),
            Grants::Supplied { available, .. } => *available,
        }
    }

    pub(super) fn retained(&self) -> bool {
        self.observers.retained() || self.available() != self.capacity()
    }

    pub(super) fn track(&mut self, holding: HoldingAccess<UnitPermit>) {
        let grant = WeakGrant::new(holding);
        match &mut self.grants {
            Grants::Inline(grants) => {
                let position = grants
                    .iter_mut()
                    .find(|grant| grant.is_none())
                    .expect("prepaid INSPECT branch");
                *position = Some(grant);
            }
            Grants::Supplied {
                positions,
                free,
                available,
            } => {
                let slot = free.expect("prepaid INSPECT branch");
                let Position::Free(next) = positions[slot.index()] else {
                    unreachable!("free inspection position")
                };
                *free = next;
                positions[slot.index()] = Position::Grant(grant);
                *available -= 1;
            }
        }
    }

    fn original(&self, index: usize) -> Option<WeakGrant<UnitPermit>> {
        match &self.grants {
            Grants::Inline(grants) => grants[index],
            Grants::Supplied { positions, .. } => match positions[index] {
                Position::Grant(grant) => Some(grant),
                Position::Free(_) => None,
            },
        }
    }

    fn remove(&mut self, index: usize, original: WeakGrant<UnitPermit>) {
        if self.original(index) != Some(original) {
            return;
        }
        match &mut self.grants {
            Grants::Inline(grants) => grants[index] = None,
            Grants::Supplied {
                positions,
                free,
                available,
            } => {
                positions[index] = Position::Free(free.replace(Slot::new(index).unwrap()));
                *available += 1;
            }
        }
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
            || !matches!(&self.inspection.grants, Grants::Inline(grants) if grants.iter().all(Option::is_none))
        {
            return Err(storage);
        }
        let mut free = None;
        for (index, position) in storage.positions.iter_mut().enumerate().rev() {
            *position = Position::Free(free);
            free = Slot::new(index);
        }
        self.inspection.grants = Grants::Supplied {
            positions: &mut storage.positions,
            free,
            available: N,
        };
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
            .acquire(|units| Ok::<_, Error>(units.record(unit)?.inspection.capacity()))??;
        for index in 0..capacity {
            let original = self.state.acquire(|units| {
                Ok::<_, Error>(units.record(unit)?.inspection.original(index))
            })??;
            let Some(original) = original else { continue };
            if original.retains().map_err(Error::Inspection)? {
                continue;
            }
            self.state.acquire(|units| {
                units.record(unit)?.inspection.remove(index, original);
                Ok::<_, Error>(())
            })??;
        }
        Ok(())
    }
}
