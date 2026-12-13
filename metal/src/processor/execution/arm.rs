//! AAPCS64 and EL1 IRQ frame shapes for Image-selected execution.

use core::mem::offset_of;

use crate::processor::entry::arm::Vectors;

pub type Entry = extern "C" fn(*const ()) -> !;
pub type Dispatch = extern "C" fn(&mut Frame) -> bool;

pub const PREDICATES: usize = 17;
pub const STREAMING_ENABLED: usize = 1 << 2;
pub const HAS_ZT0: usize = 1 << 3;
pub const ZA_SLICES: usize = 16;

use crate::processor::execution::transfer::{NativeFrame, Slot, Transfer};
pub type Saved = Slot<[u128; 16]>;
pub type Frame = Slot<[u128; 73]>;
/// Native register image for one synchronous EL0 integer step.
#[repr(C)]
pub struct UserFrame {
    pub registers: [u64; 31],
    pub stack: usize,
    pub pc: usize,
    pub state: u64,
    pub syndrome: u64,
    pub thread: u64,
}

impl UserFrame {
    pub fn is_svc_zero(&self) -> bool {
        self.syndrome == (0x15 << 26 | 1 << 25)
    }
}

/// The actual native Execution entry, save and return implementation.
///
/// # Safety
/// The implementation uses these exact frame layouts, preserves the required
/// state, and transfers through the original stack and return context. IRQ
/// vectors access only the installed stack and invoke the configured dispatch
/// with the original frame borrow. If dispatch rejects it, the vector selects
/// the original terminal entry without continuing the interrupted context.
pub unsafe trait Execution {
    /// # Safety
    /// Query only on the admitted local processor with its entry controls held.
    unsafe fn profile_ready() -> bool;
    /// The unique frame shape delivered by this provider’s native entry.
    type Capture: NativeFrame;

    const VECTORS: Vectors;
    /// Enter and capture the original admitted integer EL0 context. The
    /// caller retains the frame, native mappings, stacks and entry tables.
    const ENTER_USER: unsafe extern "C" fn(*mut UserFrame);

    /// # Safety
    /// The local PE retains the admitted IRQ stack and both vector tables.
    unsafe fn install(stack: usize, vectors: Vectors);

    /// # Safety
    /// Observe the original privileged entry on this PE.
    unsafe fn ordinary_irq_stack() -> Option<usize>;

    /// # Safety
    /// Read the controls only in the admitted EL1 execution profile.
    unsafe fn maskable() -> bool;

    /// # Safety
    /// Observe the live privileged access controls on the original PE.
    unsafe fn integer_user() -> bool;
}

/// Immutable binding to one Image's native operations and original dispatch.
#[repr(C)]
pub struct ExecutionSet {
    dispatch: Dispatch,
    pub(crate) vectors: Vectors,
    pub(crate) transfer: Transfer<Saved, Frame>,

    pub(crate) profile_ready: unsafe fn() -> bool,

    pub install: unsafe fn(usize, Vectors),
    pub(crate) ordinary_irq_stack: unsafe fn() -> Option<usize>,
    pub(crate) maskable: unsafe fn() -> bool,
    pub(crate) integer_user: unsafe fn() -> bool,
    pub(crate) enter_user: unsafe extern "C" fn(*mut UserFrame),
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, dispatch);

    pub const fn new<E: Execution>(dispatch: Dispatch) -> Self {
        Self {
            dispatch,
            vectors: E::VECTORS,
            transfer: Transfer::bind::<E::Capture>(),

            profile_ready: E::profile_ready,

            install: E::install,
            ordinary_irq_stack: E::ordinary_irq_stack,
            maskable: E::maskable,
            integer_user: E::integer_user,
            enter_user: E::ENTER_USER,
        }
    }
}
