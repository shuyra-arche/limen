//! Resident Unit records and their original material, independent of its machine representation.

use core::num::NonZeroU64;

use crate::metal::{identity::treaty::Slot, sync::treaty::TurnLock};

use super::{
    End, Error, KernelProfile, Lifecycle, MemberPage, Origin, Scope, State, UnitId,
    inspection::Inspection, members::Members,
};

/// Actual resident Unit record storage, supplied independently of stacks.
pub struct Record<Binding, Material> {
    pub(super) generation: Option<NonZeroU64>,
    pub(super) state: State<Bound<Binding, Material>>,
    pub(super) origin: Origin,
    pub(super) hosted: bool,
    pub(super) members: Members,
    pub(super) inspection: Inspection,
}

impl<Binding, Material> Record<Binding, Material> {
    pub const EMPTY: Self = Self {
        generation: None,
        state: State::Vacant(None),
        origin: Origin {
            creator: None,
            supervisor: None,
        },
        hosted: false,
        members: Members::Inline(None),
        inspection: Inspection::EMPTY,
    };
}

pub(super) struct Bound<Binding, Material> {
    pub(super) binding: Binding,
    pub(super) material: Material,
}

/// One protected owner of the resident records and their actual material supply.
pub struct Pool<Binding: 'static, Material: 'static, Supply> {
    pub(crate) state: TurnLock<Records<Binding, Material, Supply>>,
    pub(crate) profile: KernelProfile,
    pub(crate) scope: Scope,
}

impl<Binding: 'static, Material: 'static, Supply> Pool<Binding, Material, Supply> {
    #[cfg_attr(
        not(any(limen_target, test)),
        expect(dead_code, reason = "the kernel major publishes the Unit pool")
    )]
    pub(crate) fn new(state: Records<Binding, Material, Supply>, profile: KernelProfile) -> Self {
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

    pub fn lifecycle(&self, unit: UnitId) -> Result<Lifecycle, Error> {
        self.state.acquire(|units| units.lifecycle(unit))?
    }

    pub fn origin(&self, unit: UnitId) -> Result<Origin, Error> {
        self.state.acquire(|units| Ok(units.record(unit)?.origin))?
    }

    /// Sample the first outstanding direct member.
    pub fn member(&self, supervisor: UnitId) -> Result<Option<UnitId>, Error> {
        self.state
            .acquire(|units| Ok(units.record(supervisor)?.members.first()))?
    }

    /// Copy a page of direct members strictly after the supplied identity.
    pub fn members(
        &self,
        supervisor: UnitId,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        self.state
            .acquire(|units| units.members(supervisor, after, output))?
    }

    /// Closing admission at BeginEnd and settling the last direct edge are
    /// independent of publishing the supervisor's own End.
    pub fn drained(&self, supervisor: UnitId) -> Result<bool, Error> {
        self.state.acquire(|units| {
            let record = units.record(supervisor)?;
            Ok(!matches!(record.state, State::Live(_)) && record.members.is_empty())
        })?
    }

    pub fn reap(&self, unit: UnitId) -> Result<End, Error> {
        self.reap_with_custody(unit, false)
    }

    fn reap_with_custody(&self, unit: UnitId, returned: bool) -> Result<End, Error> {
        let reap = |units: &mut Records<Binding, Material, Supply>| {
            let record = units.record(unit)?;
            if !matches!(record.state, State::Ended(_)) {
                return Err(Error::NotEnded);
            }
            if record.hosted != returned {
                return Err(Error::Custody);
            }
            units.reap(unit)
        };
        match self.state.acquire(reap)? {
            Err(Error::Inspected) => {
                self.collect_inspect(unit)?;
                self.state.acquire(reap)?
            }
            result => result,
        }
    }
}

/// Original custody of one hosted Unit generation. A live Unit retains its binding.
pub struct UnitCustody(pub(super) UnitId);

impl UnitCustody {
    pub fn unit(&self) -> UnitId {
        self.0
    }

    pub fn reap<B: 'static, M: 'static, S>(&self, pool: &Pool<B, M, S>) -> Result<End, Error> {
        pool.reap_with_custody(self.0, true)
    }
}

/// Private preparation owns the exact candidate and original claimed material.
#[must_use]
pub(crate) struct Reservation<Material> {
    pub(crate) id: UnitId,
    material: Material,
}

pub(crate) struct Records<Binding: 'static, Material: 'static, Supply> {
    pub(super) scope: Scope,
    pub(super) records: &'static mut [Record<Binding, Material>],
    free: Option<Slot>,
    retired: usize,
    supply: Supply,
}

impl<Binding: 'static, Material: 'static, Supply> Records<Binding, Material, Supply> {
    pub(crate) fn accepts(records: &[Record<Binding, Material>]) -> bool {
        !records.is_empty()
            && Slot::new(records.len() - 1).is_some()
            && records.iter().all(|record| {
                record.generation.is_none() && matches!(record.state, State::Vacant(None))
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
            record.state = State::Vacant(free);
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
        assert!(matches!(record.state, State::Vacant(_)));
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
        let State::Vacant(next) = self.records[id.slot()].state else {
            unreachable!("validated free record");
        };
        let material = claim(&mut self.supply)?;
        self.free = next;
        let record = &mut self.records[id.slot()];
        record.generation = Some(id.generation);
        record.state = State::Reserved;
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
        assert!(matches!(record.state, State::Reserved));
        assert_eq!(record.generation, Some(id.generation));
        // Private preparation consumes its generation even if never published.
        restore(&mut self.supply, reservation.material);
        self.release_slot(id);
    }

    /// The caller has revalidated the origin under this same Unit Turn.
    pub(crate) fn commit_reserved(
        &mut self,
        reservation: Reservation<Material>,
        binding: Binding,
        origin: Origin,
    ) -> UnitId {
        let Reservation { id, material } = reservation;
        assert_eq!(id.scope, self.scope);
        let record = &self.records[id.slot()];
        assert!(matches!(record.state, State::Reserved));
        assert_eq!(record.generation, Some(id.generation));
        if let Some(supervisor) = origin.supervisor {
            self.records[supervisor.slot()].members.insert(id);
        }
        let record = &mut self.records[id.slot()];
        record.state = State::Live(Bound { binding, material });
        record.hosted = false;
        record.origin = origin;
        id
    }

    pub(crate) fn check_origin(&mut self, origin: Origin) -> Result<(), Error> {
        if let Some(creator) = origin.creator {
            self.require_live(creator)?;
        }
        if let Some(supervisor) = origin.supervisor {
            let parent = self.record(supervisor)?;
            if !matches!(parent.state, State::Live(_)) {
                return Err(Error::NotLive);
            }
            if !parent.members.has_capacity() {
                return Err(Error::Capacity);
            }
        }
        Ok(())
    }

    pub(crate) fn members(
        &mut self,
        supervisor: UnitId,
        after: Option<UnitId>,
        output: &mut [Option<UnitId>],
    ) -> Result<MemberPage, Error> {
        self.record(supervisor)?.members.page(after, output)
    }

    /// Observe only the exact next free candidate or an original reservation.
    /// This does not grant publication authority or resolve a live Unit.
    pub(super) fn candidate(&self, id: UnitId) -> Result<&Record<Binding, Material>, Error> {
        if self.scope != id.scope {
            return Err(Error::Gone);
        }
        let record = self.records.get(id.slot()).ok_or(Error::Gone)?;
        let matches = match record.state {
            State::Vacant(_) => self.vacant() == Ok(id),
            State::Reserved => record.generation == Some(id.generation),
            _ => false,
        };
        if !matches {
            return Err(Error::Gone);
        }
        Ok(record)
    }

    pub(super) fn record(&mut self, id: UnitId) -> Result<&mut Record<Binding, Material>, Error> {
        if self.scope != id.scope {
            return Err(Error::Gone);
        }
        let slot = self.records.get_mut(id.slot()).ok_or(Error::Gone)?;
        if slot.generation != Some(id.generation)
            || matches!(
                slot.state,
                State::Vacant(_) | State::Reserved | State::Retired
            )
        {
            return Err(Error::Gone);
        }
        Ok(slot)
    }

    pub(crate) fn lifecycle(&mut self, id: UnitId) -> Result<Lifecycle, Error> {
        self.record(id)?.state.lifecycle()
    }

    pub(crate) fn binding(&mut self, id: UnitId) -> Result<Option<&Binding>, Error> {
        Ok(match &mut self.record(id)?.state {
            State::Live(bound) | State::Ending { binding: bound, .. } => Some(&bound.binding),
            State::Ended(_) => None,
            State::Vacant(_) | State::Reserved | State::Retired => unreachable!(),
        })
    }

    pub(crate) fn ending_binding_mut(&mut self, id: UnitId) -> Result<&mut Binding, Error> {
        match &mut self.record(id)?.state {
            State::Ending { binding, .. } => Ok(&mut binding.binding),
            _ => Err(Error::NotEnding),
        }
    }

    pub(crate) fn live_binding_mut(&mut self, id: UnitId) -> Result<&mut Binding, Error> {
        match &mut self.record(id)?.state {
            State::Live(bound) => Ok(&mut bound.binding),
            _ => Err(Error::NotLive),
        }
    }

    pub(crate) fn require_live(&mut self, id: UnitId) -> Result<(), Error> {
        if matches!(self.record(id)?.state, State::Live(_)) {
            Ok(())
        } else {
            Err(Error::NotLive)
        }
    }

    pub(crate) fn begin_end(&mut self, id: UnitId, end: End) -> Result<(), Error> {
        self.record(id)?.state.begin_end(end)
    }

    /// The caller owns the original settlement evidence. Return the actual
    /// material inside the same protected commit, before End can be observed.
    pub(super) fn finish_with(
        &mut self,
        id: UnitId,
        restore: impl FnOnce(&mut Supply, Material),
    ) -> Result<Option<Binding>, Error> {
        let record = self.record(id)?;
        let supervisor = record.origin.supervisor;
        let Some(binding) = record.state.finish_end()? else {
            return Ok(None);
        };
        restore(&mut self.supply, binding.material);
        if let Some(supervisor) = supervisor {
            let parent = self
                .record(supervisor)
                .expect("original supervisor retained by edge");
            parent.members.remove(id);
        }
        Ok(Some(binding.binding))
    }

    pub(crate) fn reap(&mut self, id: UnitId) -> Result<End, Error> {
        let record = self.record(id)?;
        let State::Ended(end) = record.state else {
            return Err(Error::NotEnded);
        };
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
            record.state = State::Retired;
            self.retired += 1;
        } else {
            record.state = State::Vacant(self.free);
            self.free = Some(id.slot);
        }
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/record.rs"]
mod tests;

#[cfg(test)]
pub(crate) use tests::room_units;
