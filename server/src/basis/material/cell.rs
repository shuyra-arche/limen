//! Physical coordinates and identity. A location describes an instance.
//! Possession of these values alone cannot access, move or retire material.

use crate::utils::identity::treaty::{Generation, Location};
use metal::model::{ByteLength, ByteOffset, ByteRange, PhysicalRange};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CellId {
    pub(super) slot: usize,
    pub(super) generation: Generation,
}

impl CellId {
    pub(super) fn at<S>(position: &S, generation: Generation) -> Self {
        Self {
            slot: core::ptr::from_ref(position).addr(),
            generation,
        }
    }
}

/// A position supplies the issuer. Its physical extent stays fixed for this generation.
#[derive(Clone, Copy)]
pub(super) struct Cell<P> {
    pub(super) position: P,
    pub(super) range: PhysicalRange,
}

impl<S> Cell<Location<S>> {
    pub(super) fn id(self) -> CellId {
        CellId::at(self.position.storage, self.position.generation)
    }
}

/// Local bytes always start at zero, independently of the physical base.
pub(super) fn full_range(physical: PhysicalRange) -> ByteRange {
    ByteRange::new(ByteOffset::new(0), ByteOffset::new(physical.length().get()))
        .expect("nonempty physical range")
}

/// Translate a fully enclosed slice without rounding or wrapping either end.
pub(super) fn physical(extent: PhysicalRange, bytes: ByteRange) -> Option<PhysicalRange> {
    if !full_range(extent).covers(bytes) {
        return None;
    }
    extent
        .start()
        .advance(ByteLength::new(bytes.start().get()))?
        .range(bytes.length())
}

/// A byte interval in an exact Cell generation. It carries no grant.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Slice {
    pub cell: CellId,
    pub bytes: ByteRange,
}

#[cfg(test)]
#[path = "../../../tests/basis/material/cell.rs"]
mod tests;
