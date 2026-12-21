//! Byte addresses, bounds and aligned search. A coordinate by itself says
//! nothing about which records may overlap or who can use the result.

use limen_treaty::model::{NestAddress, NestRange};
use metal::model::PageSize;

/// An omitted bound delegates the address check to the native root.
#[derive(Clone, Copy)]
pub(super) struct Layout {
    window: Option<NestRange>,
}

impl Layout {
    pub(super) fn new(window: Option<NestRange>) -> Self {
        Self { window }
    }

    pub(super) fn window(self) -> Option<NestRange> {
        self.window
    }

    pub(super) fn covers(self, range: NestRange) -> bool {
        self.window.is_none_or(|window| window.covers(range))
    }
}

/// Keep the upper bound fixed and reject an empty suffix.
pub(super) fn suffix(range: NestRange, start: NestAddress) -> Option<NestRange> {
    NestRange::new(start, range.end()).filter(|tail| range.covers(*tail))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum NoFit {
    Scope,
    Capacity,
}

/// The caller chooses the lower limit and which occupied intervals block
/// this search. Every reported conflict must intersect the proposed range.
pub(super) fn first_fit(
    window: NestRange,
    floor: NestAddress,
    granule: PageSize,
    bytes: u64,
    mut conflict: impl FnMut(NestRange) -> Option<NestRange>,
) -> Result<NestRange, NoFit> {
    let mut cursor = window.start().max(floor);
    loop {
        let start = cursor
            .get()
            .checked_next_multiple_of(granule.get())
            .ok_or(NoFit::Scope)?;
        let end = start.checked_add(bytes).ok_or(NoFit::Scope)?;
        if end > window.end().get() {
            return Err(NoFit::Capacity);
        }
        let range =
            NestRange::new(NestAddress::new(start), NestAddress::new(end)).ok_or(NoFit::Scope)?;
        let Some(hit) = conflict(range) else {
            return Ok(range);
        };
        assert!(hit.overlaps(range), "a conflict must advance the search");
        cursor = hit.end();
    }
}

/// Both coordinates are byte offsets of equal width. Interpretation and
/// authority still require the selected Nest and its original live deck.
pub fn logical_range(range: metal::model::InternalRange) -> NestRange {
    NestRange::new(
        NestAddress::new(range.start().get()),
        NestAddress::new(range.end().get()),
    )
    .expect("equal-width coordinates preserve the nonempty interval")
}

/// Interpret the coordinate only. No Nest membership or grant is implied.
pub fn logical_address(address: metal::model::InternalAddress) -> NestAddress {
    NestAddress::new(address.get())
}

#[cfg(test)]
#[path = "../../../tests/basis/mapping/nest.rs"]
mod tests;
