//! Long-mode calling conventions and the selected machine entry.

use core::{mem::offset_of, sync::atomic::AtomicPtr};

use super::{Descriptor, Gate, TaskState};

/// Original processor, firmware input, stack top and admission material.
pub type MajorArrival = unsafe extern "sysv64" fn(usize, *const (), usize, *const ()) -> !;
pub type Major = unsafe extern "sysv64" fn(usize, *const (), usize, *const (), MajorArrival) -> !;
pub type MinorArrival = unsafe extern "sysv64" fn(usize, *const ()) -> !;
pub type Vector = unsafe extern "sysv64" fn() -> !;

/// Write reset bytes and operands to the caller's exclusive SIPI page.
/// The page must be writable, executable at its original physical address,
/// and unavailable to any in-flight processor startup.
pub type PrepareReset = unsafe fn(*mut u8, ResetParameters);

/// Original operands of the position-independent SIPI reset entry.
#[repr(C, packed)]
pub struct ResetParameters {
    pub gdt_limit: u16,
    pub gdt_base: u32,
    pub cr4: u32,
    pub cr3: u32,
    pub efer: u32,
    pub cr0: u32,
    pub slot: u32,
    pub destination: u32,
    pub selector: u16,
}

const _: () = {
    assert!(size_of::<ResetParameters>() == 32);
    assert!(offset_of!(ResetParameters, gdt_base) == 2);
    assert!(offset_of!(ResetParameters, selector) == offset_of!(ResetParameters, destination) + 4);
};

/// Offsets and state values of the original software-owned Minor.
///
/// # Safety
/// The state is a 32-bit atomic. The hart ID and stack top are word-sized.
/// PUBLISHED releases those fields and ENTERED belongs to the sole claimant.
pub unsafe trait MinorLayout {
    const STATE: usize;
    const PROCESSOR: usize;
    const STACK: usize;
    const ROOT: usize;
    const PUBLISHED: u32;
    const ENTERED: u32;
}

/// Privileged startup, original descriptor-table readback and CPU observation.
///
/// # Safety
/// Major qualifies ring zero and paging, masks interrupts and switches to
/// the supplied stack before using the original arrival. Minor performs
/// the reset transition, verifies and claims the original descriptor, then
/// transfers to its original stack and arrival. Readback returns actual
/// registers of the executing processor.
pub unsafe trait Startup<L: MinorLayout> {
    const MAJOR: Major;
    const MINOR: Vector;
    const PREPARE_RESET: PrepareReset;

    fn code() -> u16;
    fn gdt() -> Descriptor;
    fn idt() -> Descriptor;
    /// Check the full hardware identity before accepting a legacy APIC ID.
    fn matches_identity(processor: usize) -> bool;

    /// # Safety
    /// Execute on the admitted ring-zero processor.
    unsafe fn flags_and_cr0() -> (usize, usize);
}

#[repr(C)]
pub struct StartupSet {
    arrive: MinorArrival,
    pub major: Major,
    pub minor: Vector,
    pub prepare_reset: PrepareReset,
    pub code: fn() -> u16,
    pub gdt: fn() -> Descriptor,
    pub idt: fn() -> Descriptor,
    pub matches_identity: fn(usize) -> bool,
    pub flags_and_cr0: unsafe fn() -> (usize, usize),
}

impl StartupSet {
    pub const ARRIVE: usize = offset_of!(Self, arrive);

    pub const fn new<L: MinorLayout, S: Startup<L>>(arrive: MinorArrival) -> Self {
        Self {
            arrive,
            major: S::MAJOR,
            minor: S::MINOR,
            prepare_reset: S::PREPARE_RESET,
            code: S::code,
            gdt: S::gdt,
            idt: S::idt,
            matches_identity: S::matches_identity,
            flags_and_cr0: S::flags_and_cr0,
        }
    }
}

pub struct Observation {
    pub cause: usize,
    pub pc: usize,
    pub value: usize,
    pub stack: usize,
    pub status: usize,
}

/// Native long-mode fatal entry and the operations for its original IDT.
///
/// # Safety
/// Each of the 256 stubs occupies 16 bytes and normalizes its hardware
/// error-code slot.
/// The common prefix claims the supplied emergency stack exactly once.
/// Only the claimant may report the actual captured machine state.
pub unsafe trait Terminal {
    /// Construct the exact gates and task state used by the original IDT.
    fn gate(address: usize, selector: u16, ist: u8) -> Gate;
    fn task_state(stacks: [u64; 7]) -> TaskState;
    fn task_descriptor(base: usize, busy: bool) -> [u64; 2];
    fn long_kernel_code(descriptor: u64) -> bool;
    const USER_SEGMENTS: [u64; 2];

    const VECTORS: Vector;

    /// # Safety
    /// The IDT describes permanently mapped, initialized gates with valid
    /// code selectors for this ring-zero processor.
    unsafe fn load_idt(descriptor: Descriptor);

    fn park() -> !;
}

#[repr(C)]
pub struct TerminalSet {
    vectors: Vector,
    stack_top: &'static AtomicPtr<u8>,
    report: fn(Observation) -> !,
    pub load_idt: unsafe fn(Descriptor),
    pub gate: fn(usize, u16, u8) -> Gate,
    pub task_state: fn([u64; 7]) -> TaskState,
    pub task_descriptor: fn(usize, bool) -> [u64; 2],
    pub long_kernel_code: fn(u64) -> bool,
    pub user_segments: [u64; 2],
    pub park: fn() -> !,
}

impl TerminalSet {
    pub const VECTORS: usize = offset_of!(Self, vectors);
    pub const VECTOR_BYTES: usize = 16;
    pub const STACK_TOP: usize = offset_of!(Self, stack_top);

    pub const fn new<T: Terminal>(
        stack_top: &'static AtomicPtr<u8>,
        report: fn(Observation) -> !,
    ) -> Self {
        Self {
            vectors: T::VECTORS,
            stack_top,
            report,
            load_idt: T::load_idt,
            gate: T::gate,
            task_state: T::task_state,
            task_descriptor: T::task_descriptor,
            long_kernel_code: T::long_kernel_code,
            user_segments: T::USER_SEGMENTS,
            park: T::park,
        }
    }

    pub fn vector_address(&self, vector: u8) -> usize {
        self.vectors as *const () as usize + usize::from(vector) * Self::VECTOR_BYTES
    }

    /// # Safety
    /// The current processor has claimed the original emergency stack and
    /// reached it with its actual observed frame.
    pub unsafe fn report(&self, observation: Observation) -> ! {
        (self.report)(observation)
    }
}
