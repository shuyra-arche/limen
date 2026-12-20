//! Logical page coordinates. A position can be checked against any lane of
//! records with the same scope and fixed page ranges. No payload is assumed.

use crate::utils::{
    identity::treaty::Key,
    index::lane::{Lane, Ranged},
};
use limen_treaty::model::{PageCount as Pages, PageOffset, PageRange};
use metal::model::{ByteLength, ByteRange, PageCount, PageSize};

/// Immutable coordinates of one logical instance. The issuer checks the
/// page count before binding a layout to its permanent position.
#[derive(Clone, Copy)]
pub(super) struct Layout {
    pages: PageCount,
    pub(super) granule: PageSize,
}

impl Layout {
    pub(super) fn new(pages: PageCount, granule: PageSize) -> Self {
        Self { pages, granule }
    }

    pub(super) fn covers(self, range: PageRange) -> bool {
        range.end().get() <= self.pages.get()
    }

    pub(super) fn contains(self, page: PageOffset) -> bool {
        page.get() < self.pages.get()
    }

    pub(super) fn extent(self) -> Option<PageRange> {
        PageOffset::new(0).range(Pages::new(self.pages.get()))
    }

    pub(super) fn place(self, start: PageOffset, length: ByteLength) -> Option<PageRange> {
        let pages = self.granule.covering(length);
        start
            .range(Pages::new(pages.get()))
            .filter(|range| self.covers(*range))
    }

    /// Translate the exact local byte window without assuming admission.
    /// Its original record checks coverage under the Turn, after checking
    /// generation and phase. This preserves the order of refusal reasons.
    pub(super) fn select(self, start: PageOffset, bytes: ByteRange) -> Option<PageRange> {
        let page = |offset| start.get().checked_add(offset).map(PageOffset::new);
        let first = page(bytes.start().get() / self.granule.get())?;
        let end = page(1 + (bytes.end().get() - 1) / self.granule.get())?;
        PageRange::new(first, end)
    }
}

/// The issuing instance, local generation and start identify the exact
/// placement. Moving back to the same coordinate produces a different key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HeldAt<S> {
    pub start: PageOffset,
    key: Key<S>,
}

impl<S: Copy + Eq> HeldAt<S> {
    pub fn flat(self) -> S {
        self.key.scope()
    }

    pub(super) fn local(self) -> (PageOffset, Key<()>) {
        (self.start, self.key.local())
    }

    pub(super) fn at(flat: S, (start, key): (PageOffset, Key<()>)) -> Self {
        Self {
            start,
            key: key.in_scope(flat),
        }
    }

    pub(super) fn in_lane(self) -> Key<Option<S>> {
        self.key.local().in_scope(Some(self.flat()))
    }

    pub(super) fn lookup<T: Ranged<Coordinate = PageOffset>>(
        self,
        lane: &Lane<Option<S>, T>,
    ) -> Option<&T> {
        lane.records()
            .get(self.in_lane())
            .filter(|entry| entry.range().start() == self.start)
    }

    pub(super) fn lookup_mut<T: Ranged<Coordinate = PageOffset>>(
        self,
        lane: &mut Lane<Option<S>, T>,
    ) -> Option<&mut T> {
        lane.get_mut(self.in_lane())
            .filter(|entry| entry.range().start() == self.start)
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/hold/flat.rs"]
mod tests;
