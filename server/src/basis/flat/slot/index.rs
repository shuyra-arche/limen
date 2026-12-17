//! The original sparse interval index and its prepaid issuance capacity.

use core::cmp::Ordering;
use limen_treaty::model::{PageOffset, PageRange};

use crate::utils::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    index::{Insertion, Link, Tree},
};

use super::super::{Error, FlatId, FlatTurn, care::PreparedExit, data::SettledContent};
use super::{Cell, Disposition, HeldAt, SlotId, SlotObservation, SlotRecord};

pub struct SlotStorage<const CAPACITY: usize> {
    entries: [Entry<SlotRecord>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> SlotStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for SlotStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

/// An exact insertion preflight for this uninterrupted Flat Turn. Rotations
/// or removals invalidate the tree position.
pub(in crate::basis::flat) struct SlotInsertion<'held> {
    at: HeldAt,
    pub(super) range: PageRange,
    _turn: FlatTurn<'held>,
}

impl SlotInsertion<'_> {
    pub(in crate::basis::flat) fn at(&self) -> HeldAt {
        self.at
    }
}

pub(in crate::basis::flat) struct SlotIndex {
    entries: GenerationTable<'static, FlatId, SlotRecord>,
    tree: Tree,
    last: Option<Generation>,
}

impl SlotIndex {
    pub(in crate::basis::flat) fn new<const CAPACITY: usize>(
        id: FlatId,
        storage: &'static mut SlotStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        let entries =
            GenerationTable::new(id, &mut storage.entries).map_err(|_| Error::Capacity)?;
        Ok(Self {
            entries,
            tree: Tree::new(&mut storage.links),
            last: None,
        })
    }

    pub(in crate::basis::flat) fn is_empty(&self) -> bool {
        self.tree.is_empty()
    }

    pub(in crate::basis::flat) fn recycle(&mut self, id: FlatId) {
        assert!(self.is_empty());
        self.entries
            .advance_empty_scope(id)
            .expect("fully retired SlotRecord storage");
        self.last = None;
    }

    pub(in crate::basis::flat) fn original(&self, at: HeldAt) -> Result<&SlotRecord, Error> {
        self.entries
            .get(at.slot.0)
            .filter(|slot| Self::matches(at, slot))
            .ok_or(Error::Gone)
    }

    pub(in crate::basis::flat) fn original_mut(
        &mut self,
        at: HeldAt,
    ) -> Result<&mut SlotRecord, Error> {
        self.entries
            .get_mut(at.slot.0)
            .filter(|slot| Self::matches(at, slot))
            .ok_or(Error::Gone)
    }

    fn matches(at: HeldAt, slot: &SlotRecord) -> bool {
        at.in_scope(at.flat) && at.start == slot.range.start() && at.slot.1 == slot.serial
    }

    fn held_at(key: Key<FlatId>, slot: &SlotRecord) -> HeldAt {
        HeldAt {
            flat: key.scope(),
            start: slot.range.start(),
            slot: SlotId(key, slot.serial),
        }
    }

    pub(in crate::basis::flat) fn containing(&self, offset: PageOffset) -> Option<SlotObservation> {
        let slot = self.tree.find(|slot| {
            let range = self
                .entries
                .published_at(slot.index())
                .expect("indexed SlotRecord")
                .1
                .range;
            if offset < range.start() {
                Ordering::Less
            } else if offset >= range.end() {
                Ordering::Greater
            } else {
                Ordering::Equal
            }
        })?;
        let (key, slot) = self
            .entries
            .published_at(slot.index())
            .expect("indexed SlotRecord");
        Some(SlotObservation {
            held: Self::held_at(key, slot),
            range: slot.range,
            cell: slot.cell.id(),
            physical: slot.cell.physical(),
        })
    }

    pub(in crate::basis::flat) fn lower_bound(
        &self,
        offset: PageOffset,
    ) -> Option<(HeldAt, &SlotRecord)> {
        let slot = self.tree.lower_bound(|slot| {
            let (_, slot) = self
                .entries
                .published_at(slot.index())
                .expect("indexed SlotRecord");
            offset.cmp(&slot.range.start())
        })?;
        let (key, slot) = self
            .entries
            .published_at(slot.index())
            .expect("indexed SlotRecord");
        Some((Self::held_at(key, slot), slot))
    }

    fn position(&self, range: PageRange) -> Result<Insertion, Error> {
        self.tree
            .prepare(|slot| {
                let existing = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed SlotRecord")
                    .1
                    .range;
                if range.end() <= existing.start() {
                    Ordering::Less
                } else if range.start() >= existing.end() {
                    Ordering::Greater
                } else {
                    Ordering::Equal
                }
            })
            .map_err(|_| Error::Conflict)
    }

    pub(in crate::basis::flat) fn prepare<'held>(
        &self,
        turn: FlatTurn<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        let serial = Generation::next(self.last).ok_or(Error::Exhausted)?;
        self.position(range)?;
        let key = self.entries.next_key().map_err(reserve_error)?;
        let at = HeldAt {
            flat: key.scope(),
            start: range.start(),
            slot: SlotId(key, serial),
        };
        Ok(SlotInsertion {
            at,
            range,
            _turn: turn,
        })
    }

    pub(in crate::basis::flat) fn publish<'held>(
        &mut self,
        _turn: FlatTurn<'held>,
        insertion: SlotInsertion<'held>,
        slot: SlotRecord,
    ) -> HeldAt {
        let at = insertion.at;
        let SlotId(key, serial) = at.slot;
        assert_eq!(slot.range, insertion.range);
        assert_eq!(slot.serial, serial);
        assert_eq!(self.entries.next_key(), Ok(key));
        assert_eq!(Generation::next(self.last), Some(serial));
        // A prior deletion can rotate the tree without advancing its issue serial.
        let position = self
            .position(slot.range)
            .expect("preflighted SlotRecord interval");
        let reservation = self.entries.reserve().expect("preflighted SlotRecord slot");
        assert!(self.entries.publish(reservation, slot).is_ok());
        self.tree.insert(key.slot(), position);
        self.last = Some(serial);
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
        let mut last = self.last;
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
        self.entries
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
        let key = expected.slot.0;
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original SlotRecord");
        let (reclamation, slot) = self.entries.reclaim(key).expect("detached SlotRecord");
        self.entries
            .release(reclamation)
            .expect("settled SlotRecord");
        slot.cell
    }
}

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}
