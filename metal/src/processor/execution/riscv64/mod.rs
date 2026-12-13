//! RV64 machine frame shapes and Image-selected execution operations.

use core::mem::offset_of;

use crate::processor::entry::riscv64::{Entry as EntryRegisters, Vector};

pub const SIE: usize = 1 << 1;
pub const INTERRUPTS_PREVIOUS: usize = 1 << 5;
pub const SUPERVISOR_PREVIOUS: usize = 1 << 8;
pub const FS_MASK: usize = 3 << 13;
pub const VS_MASK: usize = 3 << 9;
pub const WRITABLE_EXTENSIONS: usize = FS_MASK | VS_MASK;
pub const EXTENSION_MASK: usize = WRITABLE_EXTENSIONS | (3 << 15);

pub type Entry = extern "C" fn(*const ()) -> !;
pub type EnterUser = unsafe extern "C" fn(*const UserFrame, *mut UserFrame);
pub type Dispatch = extern "C" fn(&mut Frame, usize) -> bool;
pub type CaptureUser = extern "C" fn(&UserFrame, usize) -> *const UserFrame;
pub type PanicStack = extern "C" fn() -> usize;

use crate::processor::execution::transfer::{NativeFrame, Slot, Transfer};
pub type Saved = Slot<[u64; 14]>;
pub type Frame = Slot<[u64; 36]>;
pub type UserFrame = Slot<[u64; 36]>;

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(size_of::<Saved>() == 112);
    assert!(size_of::<Frame>() == 288);
    assert!(size_of::<Frame>().is_multiple_of(16));
};

/// Outcome of advancing a captured User call past its instruction.
pub enum Advance {
    WrongCause,
    OutOfRange,
    Advanced,
}

/// Operations specific to the supervisor's retained User return.
pub trait SupervisorUser: crate::processor::execution::NativeUser {
    fn state(&self) -> usize;
    fn reset(&mut self, status: usize);
    fn report(&self) -> (usize, usize, [usize; 2]);
    fn advance(&mut self, cause: usize) -> Advance;
}

/// Machine execution through an Image's original resident and IRQ stack.
///
/// # Safety
/// The implementation must preserve these exact psABI, trap and extension
/// layouts. Its vector may reach ordinary code only on the admitted IRQ
/// stack with native extensions closed. User capture must restore the
/// original supervisor caller. Callers retain the storage, admission and
/// authority for any installation, resume or component transfer.
pub unsafe trait Execution {
    fn page_fault(cause: usize) -> Option<crate::processor::treaty::PageFaultCause>;
    fn integer(status: crate::processor::description::riscv64::status::Status) -> bool;
    /// The unique frame shape delivered by this provider’s native entry.
    type Capture: NativeFrame;
    type User: SupervisorUser;

    const VECTOR: Vector;
    const ENTER_USER: EnterUser;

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
}

/// The original Image callbacks. They retain the checked switch, panic and
/// return permits. The Backend merely enters them at their native boundaries.
#[repr(C)]
pub struct Callbacks {
    pub dispatch: Dispatch,
    pub capture_user: CaptureUser,
    pub panic_stack: PanicStack,
}

#[repr(C)]
pub struct ExecutionSet {
    callbacks: Callbacks,
    pub vector: Vector,
    pub(crate) user: crate::processor::execution::user::UserSet<UserFrame>,
    pub(crate) transfer: Transfer<Saved, Frame>,

    pub(crate) user_state: fn(&UserFrame) -> usize,
    pub(crate) user_reset: fn(&mut UserFrame, usize),
    pub(crate) user_report: fn(&UserFrame) -> (usize, usize, [usize; 2]),
    pub(crate) user_advance: fn(&mut UserFrame, usize) -> Advance,
    pub(crate) enter_user: EnterUser,
    pub(crate) page_fault: fn(usize) -> Option<crate::processor::treaty::PageFaultCause>,
    pub(crate) integer: fn(crate::processor::description::riscv64::status::Status) -> bool,

    pub install: unsafe fn(EntryRegisters),
    pub(crate) fault: unsafe fn() -> (usize, u64),
    pub(crate) trap_value: unsafe fn() -> usize,
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, callbacks.dispatch);
    pub const CAPTURE_USER: usize = offset_of!(Self, callbacks.capture_user);
    pub const PANIC_STACK: usize = offset_of!(Self, callbacks.panic_stack);

    pub const fn new<E: Execution>(callbacks: Callbacks) -> Self {
        Self {
            callbacks,
            vector: E::VECTOR,
            user: crate::processor::execution::user::UserSet::bind::<E::User>(),
            transfer: Transfer::bind::<E::Capture>(),

            user_state: |slot| unsafe { (&*core::ptr::from_ref(slot).cast::<E::User>()).state() },
            user_reset: |slot, status| unsafe {
                (&mut *core::ptr::from_mut(slot).cast::<E::User>()).reset(status)
            },
            user_report: |slot| unsafe { (&*core::ptr::from_ref(slot).cast::<E::User>()).report() },
            user_advance: |slot, cause| unsafe {
                (&mut *core::ptr::from_mut(slot).cast::<E::User>()).advance(cause)
            },
            enter_user: E::ENTER_USER,
            page_fault: E::page_fault,
            integer: E::integer,

            install: E::install,
            fault: E::fault,
            trap_value: E::trap_value,
        }
    }
}
