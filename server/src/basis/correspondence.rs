//! Coordinate conversion shared by a one-shot mapping and a bound source.
//! No authority, generation or live mapping is implied by either value.
use limen_treaty::model::{ByteLength, NestAddress, NestRange, PageCount, PageOffset, PageRange};
use metal::model::PageSize;

#[derive(Clone, Copy)]
pub(crate) struct PageWindow {
    pub(crate) pages: PageRange,
    pub(crate) granule: PageSize,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct MappedPage {
    pub(crate) range: NestRange,
    pub(crate) offset: PageOffset,
}

impl PageWindow {
    pub(super) fn fits(self, bytes: u64) -> bool {
        self.pages.length().get().checked_mul(self.granule.get()) == Some(bytes)
    }

    pub(crate) fn covers(self, span: NestRange) -> bool {
        span.start().get().is_multiple_of(self.granule.get()) && self.fits(span.length().get())
    }

    /// Resolve any byte of a fault. A publication must additionally match
    /// the complete returned range, including both boundaries.
    pub(crate) fn locate(self, span: NestRange, address: NestAddress) -> Option<MappedPage> {
        if !self.covers(span) || !span.contains(address) {
            return None;
        }
        let size = self.granule.get();
        let delta = address.distance(span.start())?.get();
        let start = span
            .start()
            .advance(ByteLength::new(delta - delta % size))?;
        let range = start.range(ByteLength::new(size))?;
        let offset = self.pages.start().advance(PageCount::new(delta / size))?;
        Some(MappedPage { range, offset })
    }
}

#[cfg(test)]
#[path = "../../tests/basis/correspondence.rs"]
mod tests;
