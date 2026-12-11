//! Exact x86_64 native save images.

pub const FXSAVE_BYTES: usize = 512;
pub const AVX_XCR0: u32 = 0b111;
pub const AVX_XSAVE_BYTES: usize = 832;

#[cfg(target_arch = "x86_64")]
mod native;
#[cfg(target_arch = "x86_64")]
pub use native::*;
