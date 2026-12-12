//! Win64 continuations, interrupt frames and bounded CPL3 transfers.

use core::mem::offset_of;

use crate::processor::entry::x86_64::{Gate, IDT_ENTRIES, TaskState};

use super::{AVX_XSAVE_BYTES, FXSAVE_BYTES};

pub const GDT_ENTRIES: usize = 512;

/// Original resident storage. Only the one-time local installer may initialize it.
pub struct RuntimeTables {
    pub gdt: *mut [u64; GDT_ENTRIES],
    pub idt: *mut [Gate; IDT_ENTRIES],
    pub task: *mut TaskState,
    pub irq: usize,
    pub nmi: usize,
    pub double_fault: usize,
    pub terminal: usize,
    pub user: Option<usize>,
    pub vector: u8,
}

/// Confirmed selectors and extent, without any installation authority.
#[derive(Clone, Copy)]
pub struct InstalledTables {
    pub code: u16,
    pub task: u16,
    pub user: Option<(u16, u16)>,
    pub limit: u16,
}

pub const USER_ANCHOR_BYTES: usize = 32;
pub const USER_CALL: u64 = 0x100;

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

/// Original native context transfer on the Image's admitted processor.
///
/// # Safety
/// The operations must use these exact frame and stack layouts, retain
/// Win64 and SysV boundaries, and restore actual interrupted machine state.
/// IRQ entry calls the Image dispatch only on its admitted IRQ stack with
/// the original frame. User entry must return to its original supervisor
/// caller and restore its MSRs and local registers.
pub unsafe trait Execution {
    /// # Safety
    /// Query only on the admitted local processor with its entry controls held.
    unsafe fn profile_ready(interrupt: bool) -> bool;
    /// Validate the original interrupted privilege, state and instruction span.
    fn valid_frame(frame: &Frame, span: &core::ops::Range<usize>) -> bool;
    /// # Safety
    /// The original frame and dispatcher are exclusive. Retain or settle the
    /// captured state before replacing it with this exact saved continuation.
    unsafe fn project_dispatcher(frame: &mut Frame, saved: &Saved);

    const SWITCH: Switch;
    const START_STACK: StartStack;

    fn initial(stack: usize, entry: Entry) -> Saved;
    fn flags() -> usize;

    /// # Safety
    /// The caller holds the admitted local processor and its exclusive controls.
    unsafe fn integer_user() -> bool;

    /// # Safety
    /// The caller owns both continuations and their original local return
    /// relation. The saved frame and all referenced stack storage stay live.
    unsafe fn resume(frame: &Frame, outgoing: *mut Saved);

    /// # Safety
    /// The masked local installer exclusively owns these disjoint resident
    /// tables and stacks. Keep the old GDT readable, stable and mapped.
    /// Reject only before the first hardware write. After it, either confirm
    /// the complete installation or invoke the permanent terminal path.
    unsafe fn install_tables(tables: &RuntimeTables, failed: fn() -> !) -> Option<InstalledTables>;

    /// # Safety
    /// Inspect only the original tables with their published layout.
    unsafe fn matches_tables(tables: &RuntimeTables, layout: InstalledTables) -> bool;

    /// # Safety
    /// Initialize the original early IDT once before any processor uses it.
    unsafe fn initialize_idt(slots: *mut [Gate; IDT_ENTRIES]);

    /// # Safety
    /// The caller owns the original User and supervisor frames, checked
    /// mappings, live IST and anchor, and the exclusive syscall controls.
    unsafe fn step_user(frame: &mut UserFrame, anchor: usize, selectors: UserSelectors);
}

#[repr(C)]
pub struct ExecutionSet {
    dispatch: Dispatch,
    pub switch: Switch,
    pub(crate) start_stack: StartStack,
    pub(crate) initial: fn(usize, Entry) -> Saved,
    pub(crate) flags: fn() -> usize,
    pub(crate) integer_user: unsafe fn() -> bool,
    pub(crate) profile_ready: unsafe fn(bool) -> bool,
    pub(crate) valid_frame: fn(&Frame, &core::ops::Range<usize>) -> bool,
    pub(crate) project_dispatcher: unsafe fn(&mut Frame, &Saved),
    pub(crate) resume: unsafe fn(&Frame, *mut Saved),
    pub(crate) install_tables: unsafe fn(&RuntimeTables, fn() -> !) -> Option<InstalledTables>,
    pub(crate) matches_tables: unsafe fn(&RuntimeTables, InstalledTables) -> bool,
    pub(crate) initialize_idt: unsafe fn(*mut [Gate; IDT_ENTRIES]),
    pub(crate) step_user: unsafe fn(&mut UserFrame, usize, UserSelectors),
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, dispatch);

    pub const fn new<E: Execution>(dispatch: Dispatch) -> Self {
        Self {
            dispatch,
            switch: E::SWITCH,
            start_stack: E::START_STACK,
            initial: E::initial,
            flags: E::flags,
            integer_user: E::integer_user,
            profile_ready: E::profile_ready,
            valid_frame: E::valid_frame,
            project_dispatcher: E::project_dispatcher,
            resume: E::resume,
            install_tables: E::install_tables,
            matches_tables: E::matches_tables,
            initialize_idt: E::initialize_idt,
            step_user: E::step_user,
        }
    }
}
