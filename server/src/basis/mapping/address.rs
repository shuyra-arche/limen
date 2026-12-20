//! Logical address ownership: reservations, memos and retained exclusions.

use super::{DeckId, Error, Exclusion, MemoId, NestId, PierId, State, ViewId, identity::EntryId};
use crate::{
    lane::{Lane, Ranged},
    utils::identity::treaty::Key,
};
use limen_treaty::model::{NestAddress, NestRange};

impl State {
    // Neither range layer outlives its parent. Keep the caller's exact
    // Nest issue through a lookup and check it before using a local key.
    pub(super) fn local_region<T>(&self, id: EntryId<T>) -> Result<Key<()>, Error> {
        self.nest(id.nest())?;
        Ok(id.local())
    }

    pub(super) fn next_region<T: Ranged<Coordinate = NestAddress>>(
        &self,
        nest: NestId,
        lane: &Lane<(), T>,
    ) -> Result<EntryId<T>, Error> {
        if self.nest(nest).is_err() {
            return Err(Error::Scope);
        }
        let key = lane.next_key().map_err(Error::reserve)?;
        Ok(EntryId::<T>::at(nest, key))
    }

    /// First fit in a previously restricted private window. A conflict
    /// advances past at least one retained entry, even while it is closing.
    pub(crate) fn stack_candidate(
        &self,
        window: NestRange,
        bytes: u64,
    ) -> Result<NestRange, Error> {
        use crate::basis::nest::{NoFit, first_fit};
        use metal::memory::mmu::internal::PAGE_BYTES;
        use metal::model::PageSize;
        first_fit(
            window,
            NestAddress::new(PAGE_BYTES),
            PageSize::new(PAGE_BYTES).expect("native page size"),
            bytes,
            |range| {
                self.spans
                    .conflict(range)
                    .or_else(|| self.memos.conflict(range))
            },
        )
        .map_err(|error| match error {
            NoFit::Scope => Error::Scope,
            NoFit::Capacity => Error::Capacity,
        })
    }

    pub(crate) fn memo_at(&self, nest: NestId, address: NestAddress) -> Option<MemoId> {
        self.memo_at_address(nest, address).map(|(id, _)| id)
    }

    pub(crate) fn memo_range(&self, id: MemoId) -> Result<NestRange, Error> {
        Ok(self.memo(id)?.range)
    }

    pub(crate) fn has_view_exclusion(&self, source: PierId, view: ViewId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source && duty.view == view)
    }

    pub(crate) fn has_source_exclusions(&self, source: PierId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.source == source)
    }
    pub(crate) fn allows_new_effect(&self, range: NestRange) -> Result<(), Error> {
        if self
            .exclusions
            .iter()
            .flatten()
            .any(|duty| duty.range.overlaps(range))
        {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(crate) fn has_exclusions(&self) -> bool {
        self.exclusions.iter().any(Option::is_some)
    }

    pub(crate) fn has_deck_exclusions(&self, deck: DeckId) -> bool {
        self.exclusions
            .iter()
            .flatten()
            .any(|duty| duty.view.deck() == deck)
    }

    pub(crate) fn vacant_exclusion(&self) -> Result<usize, Error> {
        self.exclusions
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn check_exclusion(&self, duty: Exclusion) -> Result<(), Error> {
        self.exclusions
            .contains(&Some(duty))
            .then_some(())
            .ok_or(Error::Gone)
    }
}

impl State {
    pub(crate) fn check_reservation(&self, range: NestRange) -> Result<(), Error> {
        if self
            .entry
            .state
            .as_ref()
            .is_some_and(|parent| !parent.layout.covers(range))
        {
            return Err(Error::Scope);
        }
        // Reservations own logical coordinates, not native effects. A retained
        // exclusion is checked when a new effect is admitted.
        if self.memos.conflict(range).is_some() {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn address_settled(&self) -> bool {
        self.spans.is_empty() && self.memos.is_empty() && !self.has_exclusions()
    }
    pub(super) fn retire_address(
        &mut self,
        nest: NestId,
    ) -> Result<
        (
            Option<super::MemoId>,
            Option<(super::SpanId, super::SpanPhase)>,
        ),
        Error,
    > {
        use super::SpanPhase;
        let memo = self.next_retiring_memo(nest);
        if let Some(id) = memo {
            self.close_memo(id)?;
        }
        let span = self
            .next_retiring_span(nest)
            .and_then(|(id, phase, range)| {
                (phase == SpanPhase::Open || self.memos.conflict(range).is_none())
                    .then_some((id, phase))
            });
        Ok((memo, span))
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/mapping/address.rs"]
pub(super) mod tests;
