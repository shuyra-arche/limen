//! The original sparse interval index and its prepaid issuance capacity.

use limen_treaty::model::{PageOffset, PageRange};

use crate::utils::{
    identity::treaty::{Generation, Key, ReserveError},
    index::space::{Insertion, Ranged, RegionStorage, Space},
};

use super::super::{Error, FlatId, State, TurnScope, care::PreparedExit, data::SettledContent};
use super::{Cell, Disposition, HeldAt, SlotObservation, SlotRecord};

impl Ranged for SlotRecord {
    type Coordinate = PageOffset;

    fn range(&self) -> PageRange {
        self.range
    }
}

pub struct SlotStorage<const CAPACITY: usize>(
    pub(in crate::basis::flat) RegionStorage<SlotRecord, CAPACITY>,
);

impl<const CAPACITY: usize> SlotStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self(RegionStorage::new())
    }
}

impl<const CAPACITY: usize> Default for SlotStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

// The tree is unchanged between preflight and publication. Transfer removes
// from a distinct Flat. Replacement preflights each output after the removals.
pub(in crate::basis::flat) type SlotInsertion<'held> =
    (Insertion<PageOffset>, Key<FlatId>, TurnScope<'held>);

impl HeldAt {
    pub(in crate::basis::flat) fn lookup_mut(
        self,
        slots: &mut Space<FlatId, SlotRecord>,
    ) -> Result<&mut SlotRecord, Error> {
        slots
            .get_mut(self.key)
            .filter(|slot| slot.range.start() == self.start)
            .ok_or(Error::Gone)
    }
}

impl State {
    pub(in crate::basis::flat) fn original(&self, at: HeldAt) -> Result<&SlotRecord, Error> {
        self.check_slot_scope(at)?;
        self.slots
            .records()
            .get(at.key)
            .filter(|slot| slot.range.start() == at.start)
            .ok_or(Error::Gone)
    }

    pub(in crate::basis::flat) fn original_mut(
        &mut self,
        at: HeldAt,
    ) -> Result<&mut SlotRecord, Error> {
        self.check_slot_scope(at)?;
        at.lookup_mut(&mut self.slots)
    }

    fn held_at(key: Key<FlatId>, slot: &SlotRecord) -> HeldAt {
        HeldAt {
            start: slot.range.start(),
            key,
        }
    }

    pub(in crate::basis::flat) fn covering(
        &self,
        offset: PageOffset,
    ) -> Option<(HeldAt, &SlotRecord)> {
        let (key, slot) = self.slots.containing(offset)?;
        Some((Self::held_at(key, slot), slot))
    }

    pub(in crate::basis::flat) fn containing(&self, offset: PageOffset) -> Option<SlotObservation> {
        let (held, slot) = self.covering(offset)?;
        Some(SlotObservation {
            held,
            range: slot.range,
            cell: slot.cell.id(),
            physical: slot.cell.physical(),
        })
    }

    pub(in crate::basis::flat) fn lower_bound(
        &self,
        offset: PageOffset,
    ) -> Option<(HeldAt, &SlotRecord)> {
        let (key, slot) = self.slots.lower_bound(offset)?;
        Some((Self::held_at(key, slot), slot))
    }

    pub(in crate::basis::flat) fn prepare_slot<'held>(
        &self,
        turn: TurnScope<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        Generation::next(self.instance()?.issued).ok_or(Error::Exhausted)?;
        let position = self.slots.position(range).map_err(|_| Error::Conflict)?;
        let key = self.slots.records().next_key().map_err(reserve_error)?;
        Ok((position, key, turn))
    }

    pub(in crate::basis::flat) fn publish_slot<'held>(
        &mut self,
        _turn: TurnScope<'held>,
        (position, key, _): SlotInsertion<'held>,
        record: impl FnOnce(PageRange) -> SlotRecord,
    ) -> HeldAt {
        let issued = Generation::next(self.instance().expect("preflighted Flat").issued)
            .expect("preflighted Flat issuance");
        let slot = record(position.range());
        let at = Self::held_at(key, &slot);
        self.slots.publish(key, position, slot);
        self.instance_mut().expect("preflighted Flat").issued = Some(issued);
        at
    }

    pub(in crate::basis::flat) fn check_replacement<const I: usize, const O: usize>(
        &self,
        inputs: [HeldAt; I],
        outputs: [PageRange; O],
    ) -> Result<(), Error> {
        let start = inputs.first().ok_or(Error::Capacity)?.start;
        if O == 0 {
            return Err(Error::Capacity);
        }
        let mut input_end = start;
        for input in inputs {
            let range = self.original(input)?.range;
            if input_end != range.start() || range.start() >= range.end() {
                return Err(Error::Scope);
            }
            input_end = range.end();
        }
        let mut output_end = start;
        let mut last = self.instance()?.issued;
        for range in outputs {
            if output_end != range.start() || range.start() >= range.end() {
                return Err(Error::Scope);
            }
            output_end = range.end();
            last = Some(Generation::next(last).ok_or(Error::Exhausted)?);
        }
        if input_end != output_end {
            return Err(Error::Scope);
        }
        // Nonempty ordered coverage proves distinct input slots. A slot's
        // issuance count never exceeds the instance-wide count. Since at
        // least one more instance issuance is possible, deletion can reuse
        // every input slot. Recompute insertions after the actual removals.
        self.slots
            .records()
            .check_reserve(O.saturating_sub(I))
            .map_err(reserve_error)
    }

    pub(in crate::basis::flat) fn remove(&mut self, expected: HeldAt) -> Cell {
        let original = self.original(expected).expect("original SlotRecord");
        assert!(matches!(original.disposition, Disposition::Plain(None)));
        self.detach(expected)
    }

    /// Consume the original shape directly. An idle Resident cannot exit here,
    /// and settling a Care alone never surrenders the content of a live page.
    pub(in crate::basis::flat) fn remove_maintained<'held>(
        &mut self,
        exit: &PreparedExit<'held>,
        content: Option<SettledContent<'held>>,
    ) -> Cell {
        let (expected, ticket) = exit.removal(content.as_ref());
        let original = self.original(expected).expect("original maintained Slot");
        let care = match (&original.disposition, content) {
            (Disposition::Plain(Some(care)), None) => care,
            (Disposition::MaintainedData { care, data }, Some(_)) => {
                assert!(!data.has_pending());
                care
            }
            _ => unreachable!("preflighted disposition and its matching exit"),
        };
        assert_eq!(care.request(), ticket);
        assert!(care.receiver().is_none());
        self.detach(expected)
    }

    fn detach(&mut self, expected: HeldAt) -> Cell {
        self.slots.remove(expected.key).cell
    }
}

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}
