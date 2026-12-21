//! The protected contents of one Flat. Only this module edits the Lane.
//! A held position must match the Flat, local generation and start page.
//! Check replacements before moving any disposition. Recompute their
//! insertion points after removing the originals under the same Turn.

use super::{
    CareRequestId, Error, Flat, FlatDelete, FlatId, FlatRetirement, FlatStorage, Generation, Phase,
    TurnAccess, TurnPlan, TurnScope,
    data::{Data, Publication, SettledContent, Source},
    maintenance::{CareBinding, PreparedExit},
};
use crate::{
    basis::{
        cell::CellId,
        material::{CellLocator, Disposition},
    },
    lane::{Insertion, Lane, Ranged, RegionStorage},
    utils::identity::treaty::{Key, Outcome, ReserveError},
};
use core::ptr;
use limen_treaty::model::{PageOffset, PageRange};
use metal::model::PhysicalRange;

pub struct State {
    instance: Option<Instance>,
    slots: Lane<Option<FlatId>, SlotRecord>,
}

pub(super) struct Instance {
    // Every placement, including replacement, spends this common budget.
    // DELETE closes issuance before any exit. No count can be spent after
    // that transition, even if every physical Slot becomes available.
    issuance: Outcome<core::convert::Infallible, Option<Generation>, ()>,
    pub(super) retirement: &'static FlatRetirement,
    // A content source fixes the interpretation of this generation's
    // coordinates even before the first Slot or after the last Span.
    pub(super) source: Option<Source>,
}

pub type HeldAt = super::flat::HeldAt<FlatId>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlotObservation<Slot = HeldAt> {
    pub held: Slot,
    pub range: PageRange,
    pub cell: CellId,
    pub physical: PhysicalRange,
}

impl SlotObservation<Key<()>> {
    /// A completed conversion shares the Flat across all its Slots. The
    /// inserted range supplies the start for the public projection.
    pub(super) fn observe(self, flat: FlatId) -> SlotObservation {
        SlotObservation {
            held: HeldAt::at(flat, (self.range.start(), self.held)),
            range: self.range,
            cell: self.cell,
            physical: self.physical,
        }
    }
}

// Only the instance selects ordinary or recoverable admission. The
// original Slot owns the actual Care, publication and pending decision.
// Idle ordinary Slots and new Candidates both start without a publication.
pub struct SlotRecord {
    pub(super) range: PageRange,
    pub(super) cell: Disposition,
    care: Option<CareBinding>,
    data: Data,
}

impl SlotRecord {
    pub(super) fn care(&self) -> Option<CareBinding> {
        self.care
    }

    pub(super) fn care_mut(&mut self) -> Option<&mut CareBinding> {
        self.care.as_mut()
    }

    // A content operation needs both the original source's directory
    // and a live Care. An idle Resident cannot prepare a decision.
    pub(super) fn data(&self) -> Option<&Data> {
        self.care.as_ref().map(|_| &self.data)
    }

    pub(super) fn data_mut(&mut self) -> Option<&mut Data> {
        self.care.as_ref().map(|_| &mut self.data)
    }

    pub(super) fn publication(&self, flat: FlatId) -> Option<Publication> {
        self.data.publication(flat)
    }

    pub(super) fn bind_care(&mut self, request: CareRequestId) {
        assert!(self.care.is_none() && !self.data.has_pending());
        self.care = Some(CareBinding::new(request));
    }
}

impl Ranged for SlotRecord {
    type Coordinate = PageOffset;

    fn range(&self) -> PageRange {
        self.range
    }
}

pub type SlotStorage<const N: usize> = RegionStorage<SlotRecord, N>;

// Keep the checked position and the original Turn together until publication.
pub(super) struct SlotInsertion<'held> {
    position: Insertion<PageOffset>,
    key: Key<Option<FlatId>>,
    _turn: TurnScope<'held>,
}

impl<'turn> SlotInsertion<'turn> {
    // A private or shared Cell enters the exact position that passed HOLD.
    // Consume the insertion in its original Turn, after the material moved.
    pub(super) fn hold(self, held: &mut TurnAccess<'turn>, cell: Disposition) -> HeldAt {
        let flat = self.key.scope().expect("preflighted HOLD target");
        let turn = TurnScope::new(held);
        let state = held
            .access(&flat.storage().state)
            .expect("protected HOLD target");
        state.publish(turn, self, cell, None)
    }
}

impl FlatStorage {
    pub fn new<const CAPACITY: usize>(
        storage: &'static mut SlotStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let slots = Lane::new(None, storage).map_err(|_| Error::Capacity)?;
        Ok(Self::with_state(State {
            instance: None,
            slots,
        }))
    }
}

impl State {
    /// A new FlatStorage may still move. Bind the namespace only once
    /// the original position is permanent. Retirement keeps its last issue.
    pub(super) fn next_identity(&self, storage: &'static FlatStorage) -> Result<FlatId, Error> {
        let generation = match (self.slots.scope(), self.phase()) {
            (None, Phase::Vacant) => Generation::FIRST,
            (Some(id), Phase::Retired) if ptr::eq(id.storage(), storage) => {
                Generation::next(Some(id.generation())).ok_or(Error::Exhausted)?
            }
            _ => return Err(Error::Conflict),
        };
        Ok(FlatId::at(storage, generation))
    }
}

impl Flat {
    /// Publish the original Flat and its unique DELETE owner together.
    /// A source brings its independently consented DELETE grant. The
    /// dedicated receiver, supply and identity are checked before commit.
    pub(super) fn install(
        &self,
        held: &mut TurnAccess<'_>,
        retirement: &'static FlatRetirement,
        source: Option<Source>,
    ) -> FlatDelete {
        let state = held
            .access(&self.id.storage().state)
            .expect("original Flat slot");
        assert_eq!(state.next_identity(self.id.storage()), Ok(self.id));
        assert!(state.slots.is_empty());
        state
            .slots
            .advance_empty_scope(Some(self.id))
            .expect("settled Flat storage");
        state.instance = Some(Instance {
            issuance: Outcome::Ready(None),
            retirement,
            source,
        });
        retirement.publish(held, self)
    }
}

impl State {
    pub(super) fn instance(&self) -> Result<&Instance, Error> {
        self.instance.as_ref().ok_or(Error::Gone)
    }

    pub(super) fn instance_mut(&mut self) -> Result<&mut Instance, Error> {
        self.instance.as_mut().ok_or(Error::Gone)
    }

    pub(super) fn phase(&self) -> Phase {
        match self.instance.as_ref().map(|instance| instance.issuance) {
            None => Phase::Vacant,
            Some(Outcome::Ready(_)) => Phase::Living,
            Some(Outcome::Closing(())) => Phase::Retiring,
            Some(Outcome::Vacant) => Phase::Retired,
        }
    }

    fn issued(&self) -> Result<Option<Generation>, Error> {
        self.instance()?
            .issuance
            .ready()
            .copied()
            .ok_or(Error::Shut)
    }

    // Only a new instance can choose a different source.
    pub(super) fn recoverable(&self) -> Result<bool, Error> {
        Ok(self.instance()?.source.is_some())
    }

    // Closing bars new placements, conversions and maintenance. Existing
    // ordinary slots can still be selected, transferred out or settled.
    pub(super) fn check_ordinary(&self) -> Result<(), Error> {
        if self.recoverable()? {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(super) fn admit_ordinary(&self) -> Result<(), Error> {
        self.check_ordinary()?;
        self.check_open()
    }

    pub(super) fn check_instance(&self, id: FlatId) -> Result<(), Error> {
        if self.slots.scope() != Some(id) {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(super) fn check_open(&self) -> Result<(), Error> {
        if self.phase() != Phase::Living {
            return Err(Error::Shut);
        }
        Ok(())
    }
}

// A HeldAt already names the original storage. It neither grants nor
// retains the Slot. Discovery and the joint Turn both recheck the key.
impl HeldAt {
    pub(in crate::basis) fn discover(self) -> Result<SlotPlan, Error> {
        self.flat().storage().state.acquire(|state| {
            state.check_instance(self.flat())?;
            Ok(self.candidate(state.original(self)?.cell.reference()))
        })?
    }

    pub(super) fn candidate(self, cell: CellLocator) -> SlotPlan {
        SlotPlan { slot: self, cell }
    }

    pub(super) fn locked<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut SlotRecord, Error> {
        let state = held
            .access(&self.flat().storage().state)
            .ok_or(Error::Scope)?;
        state.check_instance(self.flat())?;
        state.original_mut(self)
    }
}

/// The proposed original Flat and Cell positions for a joint operation.
#[derive(Clone, Copy)]
pub(crate) struct SlotPlan {
    slot: HeldAt,
    cell: CellLocator,
}

impl SlotPlan {
    pub(super) fn at(self) -> HeldAt {
        self.slot
    }

    pub(in crate::basis) fn reference(self) -> CellLocator {
        self.cell
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.slot.flat().storage().state);
        self.cell.slot().plan(plan);
    }

    pub(in crate::basis) fn cell(self, held: &mut TurnAccess<'_>) -> Result<CellLocator, Error> {
        if self.slot.locked(held)?.cell.id() != self.cell.id() {
            return Err(Error::Scope);
        }
        Ok(self.cell)
    }

    // Release and ordinary DELETE both surrender the exact open Cell.
    // The caller has checked the receiver in this Turn. Transfer instead
    // moves the disposition with admission intact.
    pub(super) fn withdraw_open(self, held: &mut TurnAccess<'_>) -> Result<Disposition, Error> {
        self.cell.check_open(held)?;
        let state = held
            .access(&self.slot.flat().storage().state)
            .expect("protected source Flat");
        let disposition = state.remove(self);
        disposition
            .shut_disposition(held)
            .expect("preflighted open Cell");
        Ok(disposition)
    }
}

impl State {
    // A foreign Flat is a scope error. A stale generation or a changed
    // start within this Flat no longer names a live holding.
    fn checked_key(&self, at: HeldAt) -> Result<Key<Option<FlatId>>, Error> {
        match self.slots.scope() {
            None => Err(Error::Gone),
            Some(id) if id != at.flat() => Err(Error::Scope),
            Some(_) => Ok(at.in_lane()),
        }
    }

    pub(super) fn original(&self, at: HeldAt) -> Result<&SlotRecord, Error> {
        self.slots
            .get(self.checked_key(at)?)
            .filter(|slot| slot.range.start() == at.start)
            .ok_or(Error::Gone)
    }

    pub(super) fn original_mut(&mut self, at: HeldAt) -> Result<&mut SlotRecord, Error> {
        let key = self.checked_key(at)?;
        self.slots
            .get_mut(key)
            .filter(|slot| slot.range.start() == at.start)
            .ok_or(Error::Gone)
    }

    // Content operations need both borrows. Check the Flat before its
    // source, then resolve the exact Slot without looking it up twice.
    pub(super) fn source_and_slot_mut(
        &mut self,
        at: HeldAt,
    ) -> Result<(&mut Source, &mut SlotRecord), Error> {
        let key = self.checked_key(at)?;
        let source = self
            .instance
            .as_mut()
            .ok_or(Error::Gone)?
            .source
            .as_mut()
            .ok_or(Error::Scope)?;
        let slot = self
            .slots
            .get_mut(key)
            .filter(|slot| slot.range.start() == at.start)
            .ok_or(Error::Gone)?;
        Ok((source, slot))
    }

    fn held_at(key: Key<Option<FlatId>>, slot: &SlotRecord) -> HeldAt {
        HeldAt::at(
            key.scope().expect("published Flat"),
            (slot.range.start(), key.local()),
        )
    }

    pub(super) fn covering(&self, offset: PageOffset) -> Option<(HeldAt, &SlotRecord)> {
        let (key, slot) = self.slots.containing(offset)?;
        Some((Self::held_at(key, slot), slot))
    }

    pub(super) fn containing(&self, offset: PageOffset) -> Option<SlotObservation> {
        let (held, slot) = self.covering(offset)?;
        Some(SlotObservation {
            held,
            range: slot.range,
            cell: slot.cell.id(),
            physical: slot.cell.physical(),
        })
    }

    pub(super) fn first_slot(&self) -> Option<(HeldAt, &SlotRecord)> {
        let (key, slot) = self.slots.first()?;
        Some((Self::held_at(key, slot), slot))
    }

    // Ordinary admission and candidate grants are checked separately. Both
    // spend the same issuance budget and must fit the same page index.
    pub(super) fn prepare<'held>(
        &self,
        turn: TurnScope<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        self.admit_ordinary()?;
        self.position(turn, range)
    }

    pub(super) fn position<'held>(
        &self,
        turn: TurnScope<'held>,
        range: PageRange,
    ) -> Result<SlotInsertion<'held>, Error> {
        Generation::next(self.issued()?).ok_or(Error::Exhausted)?;
        let position = self.slots.position(range).map_err(|_| Error::Conflict)?;
        let key = self.slots.next_key().map_err(reserve_error)?;
        Ok(SlotInsertion {
            position,
            key,
            _turn: turn,
        })
    }

    pub(super) fn publish<'held>(
        &mut self,
        _turn: TurnScope<'held>,
        SlotInsertion { position, key, .. }: SlotInsertion<'held>,
        cell: Disposition,
        care: Option<CareRequestId>,
    ) -> HeldAt {
        // A candidate brings its Care. Ordinary holdings enter idle. Neither
        // path can publish after issuance closes.
        assert_eq!(self.recoverable(), Ok(care.is_some()));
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
            care: care.map(CareBinding::new),
            data: Data::empty(),
        };
        let at = Self::held_at(key, &slot);
        self.slots.publish(key, position, slot);
        *last = Some(issued);
        at
    }

    pub(super) fn check_replacement<const I: usize, const O: usize>(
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
            .check_reserve(O.saturating_sub(I))
            .map_err(reserve_error)
    }

    pub(super) fn publish_replacement(
        &mut self,
        turn: TurnScope<'_>,
        range: PageRange,
        cell: Disposition,
    ) -> SlotObservation<Key<()>> {
        let insertion = self
            .prepare(turn, range)
            .expect("preflighted replacement coverage");
        let (id, physical) = (cell.id(), cell.physical());
        SlotObservation {
            held: self.publish(turn, insertion, cell, None).local().1,
            range,
            cell: id,
            physical,
        }
    }

    pub(super) fn reopen(&mut self, at: HeldAt) -> CareBinding {
        let recoverable = self.recoverable().expect("original Flat");
        let slot = self.original_mut(at).expect("preflighted Slot");
        assert!(!slot.data.has_pending());
        assert_eq!(slot.publication(at.flat()).is_some(), recoverable);
        slot.care.take().expect("original Care")
    }

    pub(super) fn remove(&mut self, plan: SlotPlan) -> Disposition {
        let expected = plan.slot;
        let original = self.original(expected).expect("original SlotRecord");
        assert_eq!(original.cell.id(), plan.cell.id());
        self.check_ordinary().expect("ordinary Slot");
        assert!(original.care.is_none() && !original.data.has_pending());
        self.slots.remove(expected.in_lane()).cell
    }

    /// Consume the original shape directly. An idle Resident cannot exit here,
    /// and settling a Care alone never surrenders the content of a live page.
    pub(super) fn remove_maintained<'held>(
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
        self.slots.remove(expected.in_lane()).cell
    }

    pub(super) fn begin_retirement(&mut self) {
        let instance = self.instance_mut().expect("preflighted Flat");
        assert!(instance.issuance.forget(|_| Some(())));
    }

    pub(super) fn finish_retirement(&mut self) -> Result<(), Error> {
        if self.phase() != Phase::Retiring {
            return Err(Error::Scope);
        }
        assert!(self.slots.is_empty());
        if self
            .instance()?
            .source
            .as_ref()
            .is_some_and(|source| !source.settled())
        {
            return Err(Error::Conflict);
        }
        self.instance_mut()?.issuance.finish_closing();
        Ok(())
    }
}

fn reserve_error(error: ReserveError) -> Error {
    match error {
        ReserveError::IdentityExhausted => Error::Exhausted,
        _ => Error::Capacity,
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/hold/instance.rs"]
mod tests;
