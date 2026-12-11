//! AAPCS64 and EL1 IRQ frame shapes for Image-selected execution.

use core::mem::{MaybeUninit, offset_of};

use crate::processor::entry::arm::Vectors;

pub type Entry = extern "C" fn(*const ()) -> !;
pub type Dispatch = extern "C" fn(&mut Frame) -> bool;

pub const PREDICATES: usize = 17;
pub const STREAMING_ENABLED: usize = 1 << 2;
pub const HAS_ZT0: usize = 1 << 3;
pub const ZA_SLICES: usize = 16;

const MASKED: usize = 0b1111 << 6;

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

impl Frame {
    /// Project an ordinary dispatcher after its exact return was admitted.
    ///
    /// # Safety
    /// The caller owns this frame and the original saved dispatcher. The
    /// replaced asynchronous state is already retained or legally abandoned.
    pub unsafe fn project_dispatcher(&mut self, saved: &Saved) {
        let platform = self.registers[18];
        self.registers = [0; 31];
        self.registers[18] = platform;
        self.registers[19..30].copy_from_slice(&saved.preserved);
        self.registers[30] = saved.resume;
        self.simd = [0; 32];
        self.simd[8..16].copy_from_slice(&saved.vectors);
        self.stack = saved.stack;
        self.fpcr = saved.fpcr;
        self.fpsr = saved.fpsr;
        self.pc = saved.resume;
        self.state |= MASKED;
        self.predicates.fill(0);
        self.streaming &= STREAMING_ENABLED;
    }
}

pub struct ProfileControls {
    pub features: u64,
    pub additional: u64,
    pub access: usize,
}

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
    const VECTORS: Vectors;
    const SWITCH: unsafe extern "C" fn(*mut Saved, *const Saved, *const ());
    const START_STACK: unsafe extern "C" fn(usize, Entry, *const ()) -> !;
    /// Enter and capture the original admitted integer EL0 context. The
    /// caller retains the frame, native mappings, stacks and entry tables.
    const ENTER_USER: unsafe extern "C" fn(*mut UserFrame);

    fn initial(stack: usize, entry: Entry) -> Saved;

    /// # Safety
    /// The caller owns the inactive Frame, its original processor's return
    /// relation and exclusive outgoing storage. All stacks and code stay live.
    unsafe fn resume(frame: &Frame, outgoing: *mut Saved);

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
    /// Read the controls only in the admitted EL1 execution profile.
    unsafe fn profile() -> ProfileControls;

    /// # Safety
    /// The live PE has the indicated vector access and instruction support.
    unsafe fn fixed_width(streaming: bool) -> bool;

    /// # Safety
    /// Observe the live privileged access controls on the original PE.
    unsafe fn integer_user() -> bool;
}

/// Immutable binding to one Image's native operations and original dispatch.
#[repr(C)]
pub struct ExecutionSet {
    dispatch: Dispatch,
    pub vectors: Vectors,
    pub switch: unsafe extern "C" fn(*mut Saved, *const Saved, *const ()),
    pub start_stack: unsafe extern "C" fn(usize, Entry, *const ()) -> !,
    pub initial: fn(usize, Entry) -> Saved,
    pub resume: unsafe fn(&Frame, *mut Saved),
    pub install: unsafe fn(usize, Vectors),
    pub ordinary_irq_stack: unsafe fn() -> Option<usize>,
    pub maskable: unsafe fn() -> bool,
    pub profile: unsafe fn() -> ProfileControls,
    pub fixed_width: unsafe fn(bool) -> bool,
    pub integer_user: unsafe fn() -> bool,
    pub enter_user: unsafe extern "C" fn(*mut UserFrame),
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, dispatch);

    pub const fn new<E: Execution>(dispatch: Dispatch) -> Self {
        Self {
            dispatch,
            vectors: E::VECTORS,
            switch: E::SWITCH,
            start_stack: E::START_STACK,
            initial: E::initial,
            resume: E::resume,
            install: E::install,
            ordinary_irq_stack: E::ordinary_irq_stack,
            maskable: E::maskable,
            profile: E::profile,
            fixed_width: E::fixed_width,
            integer_user: E::integer_user,
            enter_user: E::ENTER_USER,
        }
    }
}
