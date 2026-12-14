//! Native save areas used by assembly and their original provider.
use metal::processor::execution::riscv64::Entry;
/// The ordinary psABI save shape. GP and TP remain local to the executing hart.
#[repr(C)]
pub struct Saved {
    pub resume: usize,
    pub stack: usize,
    pub preserved: [usize; 12],
}

impl Saved {
    pub const EMPTY: Self = Self {
        resume: 0,
        stack: 0,
        preserved: [0; 12],
    };

    pub fn from_entry(stack: usize, entry: Entry) -> Self {
        Self {
            resume: (entry as *const ()).addr(),
            stack,
            ..Self::EMPTY
        }
    }
}

/// Integer registers indexed by hardware number, with x0 unused.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Frame {
    pub registers: [usize; 32],
    pub status: usize,
    pub pc: usize,
    /// Exact still-live extension Window, or zero on an integer-only return.
    pub extension: usize,
    pub reserved: usize,
}

// The vector saves sp (x2) through t0 (x5) before this group. Return
// needs both until the end. x0 has a zero slot and needs no restore.
macro_rules! frame_registers {
    ($op:literal) => {
        concat!(
            ".irp i,1,3,4,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31\n",
            $op,
            r" x\i, {registers}+{word}*\i(sp)",
            "\n.endr"
        )
    };
}
pub(super) use frame_registers;
