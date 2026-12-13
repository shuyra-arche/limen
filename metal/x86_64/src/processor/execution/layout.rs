//! Native save areas used by assembly and their original provider.
use core::mem::offset_of;
use metal::processor::execution::x86_64::{AVX_XSAVE_BYTES, FXSAVE_BYTES};
/// Win64 nonvolatile integer registers and the complete base FP/SIMD image.
#[repr(C, align(16))]
pub struct Saved {
    pub resume: usize,
    pub stack: usize,
    pub preserved: [usize; 8],
    pub floating: [u8; FXSAVE_BYTES],
}

impl Saved {
    pub const EMPTY: Self = Self {
        resume: 0,
        stack: 0,
        preserved: [0; 8],
        floating: {
            let mut bytes = [0; FXSAVE_BYTES];
            // Initial x87 control word and MXCSR. The architectural tags
            // are empty and the register bytes form a valid FXSAVE image.
            bytes[0] = 0x7f;
            bytes[1] = 0x03;
            bytes[24] = 0x80;
            bytes[25] = 0x1f;
            bytes
        },
    };
}

/// The exact IRQ frame. The first 512 bytes also serve as a legacy FXSAVE.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub struct Frame {
    pub floating: [u8; AVX_XSAVE_BYTES],
    pub registers: [usize; 15],
    pub rip: usize,
    pub cs: usize,
    pub flags: usize,
    pub rsp: usize,
    pub ss: usize,
    pub wide: usize,
}

const _: () = {
    assert!(size_of::<Saved>() == 592);
    assert!(offset_of!(Saved, floating).is_multiple_of(16));
    assert!(offset_of!(Frame, registers) == AVX_XSAVE_BYTES);
    assert!(offset_of!(Frame, wide) == AVX_XSAVE_BYTES + 20 * size_of::<usize>());
    assert!(size_of::<Frame>() == 1024);
};
