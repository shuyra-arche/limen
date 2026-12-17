//! Logical address ownership: reservations, memos and retained exclusions.

use super::{DeckId, Error, Exclusion, MemoId, NestId, PierId, State, ViewId};
use crate::utils::identity::treaty::{GenerationTable, Key, ReserveError};
use limen_treaty::model::{NestAddress, NestRange};

impl State {
    // Only the Nest issues the parent identity. Neither range layer can
    // outlive its parent. Neither resets its own generations on reuse.
    pub(super) fn region_key(&self, local: Key<()>) -> Key<NestId> {
        local.in_scope(self.current_nest().expect("retained interval"))
    }

    pub(super) fn local_region(&self, id: Key<NestId>) -> Result<Key<()>, Error> {
        self.nest(id.scope())?;
        Ok(Key::new((), id.slot(), id.generation()))
    }

    pub(super) fn next_region<T>(
        &self,
        nest: NestId,
        records: &GenerationTable<'_, (), T>,
    ) -> Result<Key<NestId>, Error> {
        if self.current_nest() != Some(nest) {
            return Err(Error::Scope);
        }
        let position = records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(position.in_scope(nest))
    }

    /// First fit in a previously restricted private window. A conflict
    /// advances past at least one retained entry, even while it is closing.
    pub(crate) fn stack_candidate(
        &self,
        window: NestRange,
        bytes: u64,
    ) -> Result<NestRange, Error> {
        use metal::memory::mmu::internal::PAGE_BYTES;
        let mut cursor = window.start().get().max(PAGE_BYTES);
        loop {
            let start = cursor
                .checked_next_multiple_of(PAGE_BYTES)
                .ok_or(Error::Scope)?;
            let end = start.checked_add(bytes).ok_or(Error::Scope)?;
            if end > window.end().get() {
                return Err(Error::Capacity);
            }
            let range = NestRange::new(NestAddress::new(start), NestAddress::new(end))
                .ok_or(Error::Scope)?;
            let Some(hit) = self
                .spans
                .conflict(range)
                .or_else(|| self.memos.conflict(range))
            else {
                return Ok(range);
            };
            cursor = hit.end().get();
        }
    }

    pub(crate) fn memo_at(&self, address: NestAddress) -> Option<MemoId> {
        self.memo_at_address(address).map(|(id, _)| id)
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
            .and_then(|r| r.domain)
            .is_some_and(|domain| !domain.covers(range))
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
    ) -> Result<
        (
            Option<super::MemoId>,
            Option<(super::SpanId, super::SpanPhase)>,
        ),
        Error,
    > {
        use super::SpanPhase;
        let memo = self.next_retiring_memo();
        if let Some(id) = memo {
            self.close_memo(id)?;
        }
        let span = self.next_retiring_span().and_then(|(id, phase, range)| {
            (phase == SpanPhase::Open || self.memos.conflict(range).is_none())
                .then_some((id, phase))
        });
        Ok((memo, span))
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/address.rs"]
pub(super) mod tests;
