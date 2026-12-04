//! The original sparse interval index and its prepaid issuance capacity.

use core::cmp::Ordering;
use limen_treaty::model::{PageOffset, PageRange};

use crate::metal::{
    identity::treaty::{Entry, Generation, GenerationTable, Key, ReserveError},
    index::{Insertion, Link, Tree},
};

use super::super::{
    Error, FlatId, MaintenanceRequestId, content::ContentHolding, maintenance::MaintenanceBinding,
};
use super::{Cell, HeldAt, Holding, HoldingId, HoldingObservation};

pub struct HoldingStorage<const CAPACITY: usize> {
    entries: [Entry<Holding>; CAPACITY],
    links: [Link; CAPACITY],
}

impl<const CAPACITY: usize> HoldingStorage<CAPACITY> {
    pub const fn new() -> Self {
        Self {
            entries: [const { Entry::EMPTY }; CAPACITY],
            links: [Link::EMPTY; CAPACITY],
        }
    }
}

impl<const CAPACITY: usize> Default for HoldingStorage<CAPACITY> {
    fn default() -> Self {
        Self::new()
    }
}

/// An exact insertion preflight for this uninterrupted Flat Turn. Rotations
/// or removals invalidate the tree position.
pub(in crate::basis::flat) struct HoldingInsertion {
    at: HeldAt,
    range: PageRange,
    position: Insertion,
}

impl HoldingInsertion {
    pub(in crate::basis::flat) fn at(&self) -> HeldAt {
        self.at
    }
}

pub(in crate::basis::flat) struct HoldingIndex {
    entries: GenerationTable<'static, FlatId, Holding>,
    tree: Tree,
    last: Option<Generation>,
}

impl HoldingIndex {
    pub(in crate::basis::flat) fn new<const CAPACITY: usize>(
        id: FlatId,
        storage: &'static mut HoldingStorage<CAPACITY>,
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
            .recycle_empty(id)
            .expect("fully retired Holding storage");
        self.last = None;
    }

    pub(in crate::basis::flat) fn original(&self, at: HeldAt) -> Result<&Holding, Error> {
        self.entries
            .get(at.holding.0)
            .filter(|holding| Self::matches(at, holding))
            .ok_or(Error::Gone)
    }

    pub(in crate::basis::flat) fn original_mut(
        &mut self,
        at: HeldAt,
    ) -> Result<&mut Holding, Error> {
        self.entries
            .get_mut(at.holding.0)
            .filter(|holding| Self::matches(at, holding))
            .ok_or(Error::Gone)
    }

    fn matches(at: HeldAt, holding: &Holding) -> bool {
        at.in_scope(at.flat) && at.start == holding.range.start() && at.holding.1 == holding.serial
    }

    fn held_at(key: Key<FlatId>, holding: &Holding) -> HeldAt {
        HeldAt {
            flat: key.scope(),
            start: holding.range.start(),
            holding: HoldingId(key, holding.serial),
        }
    }

    pub(in crate::basis::flat) fn containing(
        &self,
        offset: PageOffset,
    ) -> Option<HoldingObservation> {
        let slot = self.tree.find(|slot| {
            let range = self
                .entries
                .published_at(slot.index())
                .expect("indexed Holding")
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
        let (key, holding) = self
            .entries
            .published_at(slot.index())
            .expect("indexed Holding");
        Some(HoldingObservation {
            held: Self::held_at(key, holding),
            range: holding.range,
            cell: holding.cell.id(),
            physical: holding.cell.physical(),
        })
    }

    pub(in crate::basis::flat) fn lower_bound(
        &self,
        offset: PageOffset,
    ) -> Option<(HeldAt, &Holding)> {
        let slot = self.tree.lower_bound(|slot| {
            let (_, holding) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Holding");
            offset.cmp(&holding.range.start())
        })?;
        let (key, holding) = self
            .entries
            .published_at(slot.index())
            .expect("indexed Holding");
        Some((Self::held_at(key, holding), holding))
    }

    pub(in crate::basis::flat) fn prepare(
        &self,
        range: PageRange,
    ) -> Result<HoldingInsertion, Error> {
        let serial = Generation::next(self.last).ok_or(Error::Exhausted)?;
        let position = self
            .tree
            .prepare(|slot| {
                let existing = self
                    .entries
                    .published_at(slot.index())
                    .expect("indexed Holding")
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
            .map_err(|_| Error::Conflict)?;
        let key = self.entries.next_key().map_err(reserve_error)?;
        let at = HeldAt {
            flat: key.scope(),
            start: range.start(),
            holding: HoldingId(key, serial),
        };
        Ok(HoldingInsertion {
            at,
            range,
            position,
        })
    }

    pub(in crate::basis::flat) fn publish(
        &mut self,
        insertion: HoldingInsertion,
        cell: Cell,
        candidate: Option<MaintenanceRequestId>,
    ) -> HeldAt {
        let HoldingInsertion {
            at,
            range,
            position,
        } = insertion;
        let HoldingId(key, serial) = at.holding;
        let reservation = self.entries.reserve().expect("preflighted Holding slot");
        assert_eq!(key, reservation.key());
        assert_eq!(Generation::next(self.last), Some(serial));
        let holding = Holding {
            serial,
            range,
            cell,
            maintenance: candidate.map(MaintenanceBinding::new),
            content: candidate.map(|_| ContentHolding::candidate()),
        };
        assert!(self.entries.publish(reservation, holding).is_ok());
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

    pub(in crate::basis::flat) fn publish_replacement(
        &mut self,
        range: PageRange,
        cell: Cell,
    ) -> HoldingObservation {
        let insertion = self
            .prepare(range)
            .expect("preflighted replacement coverage");
        let (id, physical) = (cell.id(), cell.physical());
        HoldingObservation {
            held: self.publish(insertion, cell, None),
            range,
            cell: id,
            physical,
        }
    }

    pub(in crate::basis::flat) fn remove(&mut self, expected: HeldAt) -> Cell {
        let original = self.original(expected).expect("original Holding");
        assert!(
            original.maintenance.is_none(),
            "settle original maintenance before removing its Holding"
        );
        assert!(
            original.content.is_none(),
            "settle original content before removing its Holding"
        );
        let key = expected.holding.0;
        self.tree.remove(key.slot());
        self.entries.detach(key).expect("original Holding");
        let (reclamation, holding) = self.entries.reclaim(key).expect("detached Holding");
        self.entries.release(reclamation).expect("settled Holding");
        holding.cell
    }
}

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}
