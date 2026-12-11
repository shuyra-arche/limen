//! Native EL1 entry for Image-selected Arm startup.

pub mod terminal;

use crate::memory::mmu::arm::El1Controls;

pub type Vectors = unsafe extern "C" fn() -> !;
pub type MajorArrival = unsafe extern "C" fn(usize, *const (), usize, *const ()) -> !;
pub type MinorArrival = unsafe extern "C" fn(usize, *const ()) -> !;
pub type MajorEntry =
    unsafe extern "C" fn(usize, *const (), usize, *const (), Vectors, MajorArrival) -> !;
pub type MinorEntry = unsafe extern "C" fn(*const ()) -> !;

/// The hardware inputs written into the original launch record before release.
#[repr(C)]
pub struct MinorRegisters {
    pub translation: El1Controls,
    pub cpacr: u64,
    pub vectors: Vectors,
    pub arrive: MinorArrival,
}

/// The original owner's resident launch layout.
///
/// # Safety
/// The offsets name an aligned atomic u32, two usize fields, and
/// MinorRegisters in the same resident record. Only a release of PUBLISHED
/// makes the non-atomic fields readable. ENTERED claims that publication.
pub unsafe trait MinorLayout {
    const STATE: usize;
    const PROCESSOR: usize;
    const STACK: usize;
    const REGISTERS: usize;
    const PUBLISHED: u32;
    const ENTERED: u32;
}

/// Native operations used before the ordinary processor entry is installed.
///
/// # Safety
/// Preserve the original C ABI arguments and qualify non-secure EL1. The
/// minor may access only the supplied resident layout and must acquire its
/// original publication, match its processor, and claim it before transfer
/// to the original stack and continuation. Early register observations
/// must read the executing PE and reject a different exception level.
pub unsafe trait Startup<L: MinorLayout> {
    const MAJOR: MajorEntry;
    const MINOR: MinorEntry;

    /// # Safety
    /// The current PE has access to the EL1 controls to be inherited by the
    /// target PE. The supplied entry points remain in the retained image.
    unsafe fn capture(vectors: Vectors, arrive: MinorArrival) -> MinorRegisters;

    /// # Safety
    /// The original launch record has been released and remains mapped and
    /// reserved. Complete cleaning to coherency before the wake request.
    unsafe fn clean_launch(start: *const u8, bytes: usize);

    fn masked_stack() -> bool;
    fn vector() -> Option<usize>;
}

/// One linked Image's immutable operations for this Arm entry.
pub struct StartupSet {
    pub major: MajorEntry,
    pub minor: MinorEntry,
    pub capture: unsafe fn(Vectors, MinorArrival) -> MinorRegisters,
    pub clean_launch: unsafe fn(*const u8, usize),
    pub masked_stack: fn() -> bool,
    pub vector: fn() -> Option<usize>,
}

impl StartupSet {
    pub const fn new<L: MinorLayout, S: Startup<L>>() -> Self {
        Self {
            major: S::MAJOR,
            minor: S::MINOR,
            capture: S::capture,
            clean_launch: S::clean_launch,
            masked_stack: S::masked_stack,
            vector: S::vector,
        }
    }
}
