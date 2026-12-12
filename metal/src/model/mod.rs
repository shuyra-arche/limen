//! Checked coordinates and geometry for machine addresses.

mod address;
mod geometry;

pub use address::{
    ByteCoordinate, ByteOffset, External, ExternalAddress, Internal, InternalAddress, Physical,
    PhysicalAddress, Relative,
};
pub use geometry::{Alignment, ByteLength, PageCount, PageSize, Range};

pub type PhysicalRange = Range<PhysicalAddress>;
pub type InternalRange = Range<InternalAddress>;
pub type ExternalRange = Range<ExternalAddress>;
pub type ByteRange = Range<ByteOffset>;
