//! The original sparse interval index and its prepaid issuance capacity.

use limen_treaty::model::{PageOffset, PageRange};

use crate::utils::{
    identity::treaty::{Generation, Key, ReserveError},
    index::lane::{Insertion, Lane, Ranged, RegionStorage},
};

use super::super::{
    Error, FlatId, State, TurnScope, data::SettledContent, maintenance::PreparedExit,
};
use super::{CareBinding, Data, Disposition, HeldAt, SlotObservation, SlotRecord};

impl Ranged for SlotRecord {
    type Coordinate = PageOffset;

    fn range(&self) -> PageRange {
        self.range
    }
}

pub type SlotStorage<const N: usize> = RegionStorage<SlotRecord, N>;

// The tree is unchanged between preflight and publication. Transfer removes
// from a distinct Flat. Replacement preflights each output after the removals.
pub(in crate::basis::flat) type SlotInsertion<'held> =
    (Insertion<PageOffset>, Key<Option<FlatId>>, TurnScope<'held>);

impl HeldAt {
    fn in_lane(self) -> Key<Option<FlatId>> {
        self.key.local().in_scope(Some(self.flat()))
    }

    pub(in crate::basis::flat) fn lookup_mut(
        self,
        slots: &mut Lane<Option<FlatId>, SlotRecord>,
    ) -> Result<&mut SlotRecord, Error> {
        slots
            .get_mut(self.in_lane())
            .filter(|slot| slot.range.start() == self.start)
            .ok_or(Error::Gone)
    }
}

impl State {
    pub(in crate::basis::flat) fn original(&self, at: HeldAt) -> Result<&SlotRecord, Error> {
        self.check_slot_scope(at)?;
        self.slots
            .records()
            .get(at.in_lane())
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

    fn held_at(key: Key<Option<FlatId>>, slot: &SlotRecord) -> HeldAt {
        HeldAt::at(
            key.scope().expect("published Flat"),
            (slot.range.start(), key.local()),
        )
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

    pub(in crate::basis::flat) fn first_slot(&self) -> Option<(HeldAt, &SlotRecord)> {
        let (key, slot) = self.slots.first()?;
        Some((Self::held_at(key, slot), slot))
    }

    pub(in crate::basis::flat) fn prepare_slot<'held>(
        &self,
        turn: TurnScope<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        Generation::next(self.issued()?).ok_or(Error::Exhausted)?;
        let position = self.slots.position(range).map_err(|_| Error::Conflict)?;
        let key = self.slots.records().next_key().map_err(reserve_error)?;
        Ok((position, key, turn))
    }

    pub(in crate::basis::flat) fn publish_slot<'held>(
        &mut self,
        _turn: TurnScope<'held>,
        (position, key, _): SlotInsertion<'held>,
        cell: Disposition,
        request: Option<super::super::CareRequestId>,
    ) -> HeldAt {
        // Every Recoverable placement begins under its original Care.
        assert_eq!(self.recoverable(), Ok(request.is_some()));
        let last = self
            .instance
            .as_mut()
            .expect("preflighted Flat")
            .issuance
            .ready_mut()
            .expect("open issuance");
        let issued = Generation::next(*last).expect("preflighted Flat issuance");
        let slot = SlotRecord {
            range: position.range(),
            cell,
            care: request.map(CareBinding::new),
            data: Data::empty(),
        };
        let at = Self::held_at(key, &slot);
        self.slots.publish(key, position, slot);
        *last = Some(issued);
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
        let mut last = self.issued()?;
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

    pub(in crate::basis::flat) fn remove(&mut self, expected: HeldAt) -> Disposition {
        let original = self.original(expected).expect("original SlotRecord");
        self.check_ordinary().expect("ordinary Slot");
        assert!(original.care.is_none() && !original.data.has_pending());
        self.detach(expected)
    }

    /// Consume the original shape directly. An idle Resident cannot exit here,
    /// and settling a Care alone never surrenders the content of a live page.
    pub(in crate::basis::flat) fn remove_maintained<'held>(
        &mut self,
        exit: &PreparedExit<'held>,
        content: Option<SettledContent<'held>>,
    ) -> Disposition {
        let (expected, ticket) = exit.removal(content.as_ref());
        let original = self.original(expected).expect("original maintained Slot");
        // The exact result of a content transition is indispensable
        // for every Recoverable exit, even after the publication closed.
        assert_eq!(self.recoverable(), Ok(content.is_some()));
        assert!(!original.data.has_pending());
        let care = original.care.expect("preflighted original Care");
        assert_eq!(care.request(), ticket);
        assert!(care.receiver().is_none());
        self.detach(expected)
    }

    fn detach(&mut self, expected: HeldAt) -> Disposition {
        self.slots.remove(expected.in_lane()).cell
    }
}

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}
