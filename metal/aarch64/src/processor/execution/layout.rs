//! Native save areas used by assembly and their original provider.
use core::mem::MaybeUninit;
use metal::processor::execution::arm::{PREDICATES, ZA_SLICES};
/// The ordinary AAPCS64 save shape, independent of its owner.
#[repr(C, align(16))]
pub struct Saved {
    pub resume: usize,
    pub stack: usize,
    pub preserved: [usize; 11],
    pub fpcr: u64,
    pub fpsr: u64,
    pub vectors: [u128; 8],
}

impl Saved {
    pub const EMPTY: Self = Self {
        resume: 0,
        stack: 0,
        preserved: [0; 11],
        fpcr: 0,
        fpsr: 0,
        vectors: [0; 8],
    };
}

/// Original interrupt frame for base FP/SIMD and the admitted 128-bit
/// SVE and SME profiles. An inactive ZA has no initialized matrix image.
#[repr(C, align(16))]
#[derive(Clone, Copy)]
pub struct Frame {
    pub registers: [usize; 31],
    pub stack: usize,
    pub pc: usize,
    pub state: usize,
    pub fpcr: u64,
    pub fpsr: u64,
    pub simd: [u128; 32],
    pub predicates: [u16; PREDICATES],
    pub scalable: u16,
    pub streaming: usize,
    pub matrix: MaybeUninit<[u128; ZA_SLICES + 4]>,
}
