//! Win64 continuations, interrupt frames and bounded CPL3 transfers.

use core::mem::offset_of;

use crate::processor::entry::x86_64::{Descriptor, Vector};

use super::{AVX_XSAVE_BYTES, FXSAVE_BYTES};

pub const USER_ANCHOR_BYTES: usize = 32;
pub const USER_CALL: u64 = 0x100;

const DISPATCHER_FLAGS: usize = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 16);

pub type Entry = extern "C" fn(*const ()) -> !;
pub type Switch = unsafe extern "win64" fn(*mut Saved, *const Saved, *const ());
pub type StartStack = unsafe extern "win64" fn(usize, Entry, *const ()) -> !;
pub type Dispatch = extern "sysv64" fn(&mut Frame);

/// Win64 nonvolatile integer registers and the complete base FP/SIMD image.
#[repr(C, align(16))]
pub struct Saved {
    pub resume: usize,
    pub stack: usize,
    pub preserved: [usize; 8],
    pub floating: [u8; FXSAVE_BYTES],
}

impl Saved {
    pub const EMPTY: Self = Self {
        resume: 0,
        stack: 0,
        preserved: [0; 8],
        floating: {
            let mut bytes = [0; FXSAVE_BYTES];
            // Initial x87 control word and MXCSR. The architectural tags
            // are empty and the register bytes form a valid FXSAVE image.
            bytes[0] = 0x7f;
            bytes[1] = 0x03;
            bytes[24] = 0x80;
            bytes[25] = 0x1f;
            bytes
        },
    };
}

/// The exact IRQ frame. The first 512 bytes also serve as a legacy FXSAVE.
#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub struct Frame {
    pub floating: [u8; AVX_XSAVE_BYTES],
    pub registers: [usize; 15],
    pub rip: usize,
    pub cs: usize,
    pub flags: usize,
    pub rsp: usize,
    pub ss: usize,
    pub wide: usize,
}

impl Frame {
    /// Replace a captured state with an already authorized dispatcher.
    ///
    /// # Safety
    /// The caller owns the frame and original saved dispatcher. The old
    /// asynchronous state is retained or its abandonment is authorized.
    pub unsafe fn project_dispatcher(&mut self, saved: &Saved) {
        self.registers = [0; 15];
        for (slot, value) in [11, 10, 8, 9, 3, 2, 1, 0].into_iter().zip(saved.preserved) {
            self.registers[slot] = value;
        }
        self.floating[..FXSAVE_BYTES].copy_from_slice(&saved.floating);
        if self.wide != 0 {
            self.floating[FXSAVE_BYTES..].fill(0);
            // The ordinary dispatcher starts with base xstate and no upper lanes.
            self.floating[FXSAVE_BYTES] = 0b11;
        }
        self.rsp = saved.stack;
        self.rip = saved.resume;
        self.flags &= !DISPATCHER_FLAGS;
    }
}

/// The integer image captured when the admitted User step returns.
#[repr(C)]
pub struct UserFrame {
    // Capture order: rax, rdi, rsi, rdx, r10, r8, r9, rcx, rbx, rbp,
    // r11, r12, r13, r14, r15.
    pub registers: [u64; 15],
    pub stack: usize,
    pub pc: usize,
    pub flags: u64,
    pub vector: u64,
}

const _: () = {
    assert!(size_of::<Saved>() == 592);
    assert!(offset_of!(Saved, floating).is_multiple_of(16));
    assert!(offset_of!(Frame, registers) == AVX_XSAVE_BYTES);
    assert!(offset_of!(Frame, wide) == AVX_XSAVE_BYTES + 20 * size_of::<usize>());
    assert!(size_of::<Frame>() == 1024);
    assert!(size_of::<UserFrame>() == 152);
};

/// Selectors of the already installed kernel and bounded User step.
pub struct UserSelectors {
    pub kernel_code: u16,
    pub code: u16,
    pub data: u16,
}

/// Actual processor controls before selecting an execution save profile.
pub struct ProfileControls {
    pub cr0: usize,
    pub cr4: usize,
    pub flags: usize,
}

/// Original native context transfer on the Image's admitted processor.
///
/// # Safety
/// The operations must use these exact frame and stack layouts, retain
/// Win64 and SysV boundaries, and restore actual interrupted machine state.
/// IRQ entry calls the Image dispatch only on its admitted IRQ stack with
/// the original frame. User entry must return to its original supervisor
/// caller and restore its MSRs and local registers.
pub unsafe trait Execution {
    const SWITCH: Switch;
    const START_STACK: StartStack;
    const IRQ_VECTOR: Vector;

    fn initial(stack: usize, entry: Entry) -> Saved;
    fn flags() -> usize;
    fn task_selector() -> u16;
    fn user_fault_vector(vector: u8) -> usize;
    fn cpuid(leaf: u32, subleaf: u32) -> [u32; 4];

    /// # Safety
    /// Observe the original admitted ring-zero processor.
    unsafe fn controls() -> ProfileControls;

    /// # Safety
    /// The original processor has XSAVE enabled and permits XGETBV.
    unsafe fn xcr0() -> u64;

    /// # Safety
    /// The original processor has the supervisor XSAVE capability.
    unsafe fn xss() -> u64;

    /// # Safety
    /// The caller holds the admitted local processor and its exclusive controls.
    unsafe fn integer_user() -> bool;

    /// # Safety
    /// The caller owns both continuations and their original local return
    /// relation. The saved frame and all referenced stack storage stay live.
    unsafe fn resume(frame: &Frame, outgoing: *mut Saved);

    /// # Safety
    /// The caller holds the masked processor and the initialized GDT/TSS
    /// storage. Its original IDT selectors must remain valid.
    unsafe fn install_task(gdt: Descriptor, task: u16);

    /// # Safety
    /// The caller owns the original User and supervisor frames, checked
    /// mappings, live IST and anchor, and the exclusive syscall controls.
    unsafe fn step_user(frame: &mut UserFrame, anchor: usize, selectors: UserSelectors);
}

#[repr(C)]
pub struct ExecutionSet {
    dispatch: Dispatch,
    pub switch: Switch,
    pub start_stack: StartStack,
    pub irq_vector: Vector,
    pub initial: fn(usize, Entry) -> Saved,
    pub flags: fn() -> usize,
    pub task_selector: fn() -> u16,
    pub user_fault_vector: fn(u8) -> usize,
    pub cpuid: fn(u32, u32) -> [u32; 4],
    pub controls: unsafe fn() -> ProfileControls,
    pub xcr0: unsafe fn() -> u64,
    pub xss: unsafe fn() -> u64,
    pub integer_user: unsafe fn() -> bool,
    pub resume: unsafe fn(&Frame, *mut Saved),
    pub install_task: unsafe fn(Descriptor, u16),
    pub step_user: unsafe fn(&mut UserFrame, usize, UserSelectors),
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, dispatch);

    pub const fn new<E: Execution>(dispatch: Dispatch) -> Self {
        Self {
            dispatch,
            switch: E::SWITCH,
            start_stack: E::START_STACK,
            irq_vector: E::IRQ_VECTOR,
            initial: E::initial,
            flags: E::flags,
            task_selector: E::task_selector,
            user_fault_vector: E::user_fault_vector,
            cpuid: E::cpuid,
            controls: E::controls,
            xcr0: E::xcr0,
            xss: E::xss,
            integer_user: E::integer_user,
            resume: E::resume,
            install_task: E::install_task,
            step_user: E::step_user,
        }
    }
}
