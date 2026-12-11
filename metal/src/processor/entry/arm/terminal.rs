//! Machine termination on the original emergency stack.

use core::{mem::offset_of, sync::atomic::AtomicPtr};

use super::Vectors;

/// Original observations for the terminal reporter.
pub struct Observation {
    pub slot: usize,
    pub pc: usize,
    pub value: usize,
    pub stack: usize,
    pub status: usize,
}

/// Native terminal transfers selected by the Image.
///
/// # Safety
/// The aligned vectors and the slot entry must mask exceptions, claim the
/// supplied stack pointer exactly once and avoid the interrupted stack. Only
/// the claimant may report, after switching to the emergency stack. Other
/// arrivals park without touching that stack.
pub unsafe trait Terminal {
    const VECTORS: Vectors;
    const ACCEPT: unsafe extern "C" fn(usize) -> !;
    fn park() -> !;
}

/// One Image's immutable terminal entry and original emergency material.
#[repr(C)]
pub struct TerminalSet {
    vectors: Vectors,
    accept: unsafe extern "C" fn(usize) -> !,
    stack_top: &'static AtomicPtr<u8>,
    report: fn(Observation) -> !,
    park: fn() -> !,
}

impl TerminalSet {
    pub const ACCEPT: usize = offset_of!(Self, accept);
    pub const STACK_TOP: usize = offset_of!(Self, stack_top);

    pub const fn new<T: Terminal>(
        stack_top: &'static AtomicPtr<u8>,
        report: fn(Observation) -> !,
    ) -> Self {
        Self {
            vectors: T::VECTORS,
            accept: T::ACCEPT,
            stack_top,
            report,
            park: T::park,
        }
    }

    pub fn vectors(&self) -> Vectors {
        self.vectors
    }

    /// # Safety
    /// This PE claimed and entered the original emergency stack and retains
    /// the observed terminal slot and interrupted machine registers.
    pub unsafe fn report(&self, observation: Observation) -> ! {
        (self.report)(observation)
    }

    pub fn park(&self) -> ! {
        (self.park)()
    }
}
