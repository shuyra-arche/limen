//! RV64 machine frame shapes and Image-selected execution operations.

use core::mem::offset_of;

use crate::processor::entry::riscv64::{Entry as EntryRegisters, Vector};

pub mod extension;
use extension::{Registers, Window};

pub const SIE: usize = 1 << 1;
pub const INTERRUPTS_PREVIOUS: usize = 1 << 5;
pub const SUPERVISOR_PREVIOUS: usize = 1 << 8;
pub const FS_MASK: usize = 3 << 13;
pub const VS_MASK: usize = 3 << 9;
pub const WRITABLE_EXTENSIONS: usize = FS_MASK | VS_MASK;
pub const EXTENSION_MASK: usize = WRITABLE_EXTENSIONS | (3 << 15);

pub type Entry = extern "C" fn(*const ()) -> !;
pub type Switch = unsafe fn(*mut Saved, *const Saved, *const ());
pub type StartStack = unsafe extern "C" fn(usize, Entry, *const ()) -> !;
pub type EnterUser = unsafe extern "C" fn(*const Frame, *mut Frame);
pub type RunWindow = unsafe extern "C" fn(*mut Window) -> usize;
pub type Dispatch = extern "C" fn(&mut Frame, usize) -> bool;
pub type CaptureUser = extern "C" fn(&Frame, usize) -> *const Frame;
pub type PanicStack = extern "C" fn() -> usize;
pub type Suspend = extern "C" fn(*mut ());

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

impl Frame {
    pub const EMPTY: Self = Self {
        registers: [0; 32],
        status: 0,
        pc: 0,
        extension: 0,
        reserved: 0,
    };
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Saved>() == 112);
    assert!(size_of::<Frame>() == 288);
    assert!(size_of::<Frame>().is_multiple_of(16));
};

/// Machine execution through an Image's original resident and IRQ stack.
///
/// # Safety
/// The implementation must preserve these exact psABI, trap and extension
/// layouts. Its vector may reach ordinary code only on the admitted IRQ
/// stack with native extensions closed. User capture must restore the
/// original supervisor caller. Callers retain the storage, admission and
/// authority for any installation, resume or component transfer.
pub unsafe trait Execution {
    fn integer(status: crate::processor::description::riscv64::status::Status) -> bool;
    /// Validate the original interrupted privilege, state and instruction span.
    fn valid_frame(frame: &Frame, span: &core::ops::Range<usize>) -> bool;
    /// # Safety
    /// The original frame and dispatcher are exclusive. Retain or settle the
    /// captured state before replacing it with this exact saved continuation.
    unsafe fn project_dispatcher(frame: &mut Frame, saved: &Saved);

    const VECTOR: Vector;
    const SWITCH: Switch;
    const START_STACK: StartStack;
    const ENTER_USER: EnterUser;
    const RUN_WINDOW: RunWindow;
    const FLOAT_SINGLE: Registers;
    const FLOAT_DOUBLE: Registers;
    const VECTOR_REGISTERS: Registers;

    /// # Safety
    /// Both continuations and their exact local return relations remain live.
    unsafe fn resume(frame: &Frame, outgoing: *mut Saved);

    /// # Safety
    /// The caller owns the hart and has bound the original IRQ stack and its
    /// resident. The current independent terminal vector remains installed.
    unsafe fn install(entry: EntryRegisters);

    /// # Safety
    /// Read the original captured S-mode fault before another trap can enter.
    unsafe fn fault() -> (usize, u64);

    /// # Safety
    /// Read the original captured U-mode trap before another trap can enter.
    unsafe fn trap_value() -> usize;

    /// # Safety
    /// This hart implements V, and no vector register is owned or live.
    /// Interrupts remain masked and the original VS state is Off.
    unsafe fn vector_length() -> usize;
}

/// The original Image callbacks. They retain the checked switch, panic and
/// return permits. The Backend merely enters them at their native boundaries.
#[repr(C)]
pub struct Callbacks {
    pub dispatch: Dispatch,
    pub capture_user: CaptureUser,
    pub panic_stack: PanicStack,
    pub suspend: Suspend,
}

#[repr(C)]
pub struct ExecutionSet {
    callbacks: Callbacks,
    pub vector: Vector,
    pub switch: Switch,
    pub(crate) start_stack: StartStack,
    pub(crate) enter_user: EnterUser,
    pub(crate) run_window: RunWindow,
    pub(crate) float_single: Registers,
    pub(crate) float_double: Registers,
    pub(crate) vector_registers: Registers,
    pub(crate) integer: fn(crate::processor::description::riscv64::status::Status) -> bool,
    pub(crate) valid_frame: fn(&Frame, &core::ops::Range<usize>) -> bool,
    pub(crate) project_dispatcher: unsafe fn(&mut Frame, &Saved),
    pub(crate) resume: unsafe fn(&Frame, *mut Saved),
    pub install: unsafe fn(EntryRegisters),
    pub(crate) fault: unsafe fn() -> (usize, u64),
    pub(crate) trap_value: unsafe fn() -> usize,
    pub(crate) vector_length: unsafe fn() -> usize,
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, callbacks.dispatch);
    pub const CAPTURE_USER: usize = offset_of!(Self, callbacks.capture_user);
    pub const PANIC_STACK: usize = offset_of!(Self, callbacks.panic_stack);
    pub const SUSPEND: usize = offset_of!(Self, callbacks.suspend);

    pub const fn new<E: Execution>(callbacks: Callbacks) -> Self {
        Self {
            callbacks,
            vector: E::VECTOR,
            switch: E::SWITCH,
            start_stack: E::START_STACK,
            enter_user: E::ENTER_USER,
            run_window: E::RUN_WINDOW,
            float_single: E::FLOAT_SINGLE,
            float_double: E::FLOAT_DOUBLE,
            vector_registers: E::VECTOR_REGISTERS,
            integer: E::integer,
            valid_frame: E::valid_frame,
            project_dispatcher: E::project_dispatcher,
            resume: E::resume,
            install: E::install,
            fault: E::fault,
            trap_value: E::trap_value,
            vector_length: E::vector_length,
        }
    }
}
