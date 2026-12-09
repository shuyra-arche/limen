//! Checked coordinates and geometry shared by Treaty consumers.

mod address;
mod geometry;
mod identity;

pub use address::{
    ByteCoordinate, ByteOffset, External, ExternalAddress, Internal, InternalAddress, NestAddress,
    NestSpace, PageOffset, Physical, PhysicalAddress, Relative,
};
pub use geometry::{Alignment, ByteLength, PageCount, PageSize, Range};
pub use identity::Handle;

pub type NestRange = Range<NestAddress>;
pub type PhysicalRange = Range<PhysicalAddress>;
pub type InternalRange = Range<InternalAddress>;
pub type ExternalRange = Range<ExternalAddress>;
pub type ByteRange = Range<ByteOffset>;
pub type PageRange = Range<PageOffset>;
