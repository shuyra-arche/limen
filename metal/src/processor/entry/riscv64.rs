//! Native RV64 entry using storage supplied by the Image and Server.

use core::{mem::offset_of, sync::atomic::AtomicPtr};

/// The SBI major hart, DTB address and exact linked stack top after BSS clear.
pub type MajorArrival = unsafe extern "C" fn(usize, usize, usize) -> !;
pub type MinorArrival = unsafe extern "C" fn(usize, *const ()) -> !;
pub type HartEntry = unsafe extern "C" fn(usize, usize) -> !;
pub type Vector = unsafe extern "C" fn() -> !;
pub type LocalPanic = unsafe extern "C" fn(usize) -> !;

/// Offsets and state values of the original software-owned Minor descriptor.
///
/// # Safety
/// The offsets must address its atomic 32-bit state and word-sized hart ID
/// and stack top. PUBLISHED releases those fields; ENTERED belongs solely
/// to the successful claimant.
pub unsafe trait MinorLayout {
    const STATE: usize;
    const PROCESSOR: usize;
    const STACK: usize;
    const ROOT: usize;
    const PUBLISHED: u32;
    const ENTERED: u32;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub vector: usize,
    pub scratch: usize,
}

/// The native startup entry and readback for an Image's Minor layout.
///
/// # Safety
/// The SBI entry must establish a masked state and terminal entry before using
/// any stack. It must claim the original published descriptor and check the
/// hart before loading its stack and transferring to the configured arrival.
/// The readback must observe the executing hart's actual registers.
pub unsafe trait Startup<L: MinorLayout> {
    const MINOR: HartEntry;
    fn status() -> usize;
    fn observe() -> Entry;
}

#[repr(C)]
pub struct StartupSet {
    minor: HartEntry,
    arrive: MinorArrival,
    status: fn() -> usize,
    observe: fn() -> Entry,
}

impl StartupSet {
    pub const ARRIVE: usize = offset_of!(Self, arrive);

    pub const fn new<L: MinorLayout, S: Startup<L>>(arrive: MinorArrival) -> Self {
        Self {
            minor: S::MINOR,
            arrive,
            status: S::status,
            observe: S::observe,
        }
    }

    pub fn minor(&self) -> HartEntry {
        self.minor
    }

    pub fn status(&self) -> usize {
        (self.status)()
    }

    pub fn observe(&self) -> Entry {
        (self.observe)()
    }
}

pub struct Observation {
    pub cause: usize,
    pub pc: usize,
    pub value: usize,
    pub stack: usize,
    pub status: usize,
}

/// Native fatal entry, local panic entry and processor park.
///
/// # Safety
/// The aligned vector must atomically claim the original emergency stack,
/// avoid using the interrupted stack and park losing harts. The local panic
/// entry must use the already selected local stack. Both must report the
/// actual interrupted machine state.
pub unsafe trait Terminal {
    const VECTOR: Vector;
    const LOCAL_PANIC: LocalPanic;
    fn park() -> !;
}

#[repr(C)]
pub struct TerminalSet {
    vector: Vector,
    stack_top: &'static AtomicPtr<u8>,
    local_panic: LocalPanic,
    report: fn(Observation, Option<usize>) -> !,
    park: fn() -> !,
}

impl TerminalSet {
    pub const VECTOR: usize = offset_of!(Self, vector);
    pub const STACK_TOP: usize = offset_of!(Self, stack_top);
    pub const LOCAL_PANIC: usize = offset_of!(Self, local_panic);

    pub const fn new<T: Terminal>(
        stack_top: &'static AtomicPtr<u8>,
        report: fn(Observation, Option<usize>) -> !,
    ) -> Self {
        Self {
            vector: T::VECTOR,
            stack_top,
            local_panic: T::LOCAL_PANIC,
            report,
            park: T::park,
        }
    }

    pub fn entry(&self) -> Entry {
        Entry {
            vector: self.vector as *const () as usize,
            scratch: core::ptr::from_ref(self.stack_top).addr(),
        }
    }

    /// # Safety
    /// The hart must already be on the claimed emergency stack or on the
    /// selected local panic stack, whose pointer is supplied for the latter.
    pub unsafe fn report(&self, observation: Observation, panic_sp: Option<usize>) -> ! {
        (self.report)(observation, panic_sp)
    }

    pub fn park(&self) -> ! {
        (self.park)()
    }
}
