//! Win64 continuations, interrupt frames and bounded CPL3 transfers.

use core::mem::offset_of;

use crate::processor::entry::x86_64::Descriptor;

/// Capacity and alignment only. All field offsets are defined and
/// checked in the long-mode provider that installs the tables.
#[repr(C, align(8))]
pub struct TableStorage([u8; 8304]);

/// Original resident storage. Only the one-time local installer may initialize it.
pub struct RuntimeTables {
    pub storage: *mut TableStorage,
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
pub type Dispatch = extern "sysv64" fn(&mut Frame);

#[repr(C, align(64))]
#[derive(Clone, Copy)]
pub struct AlignedFrame([u8; 1024]);

use crate::processor::execution::transfer::{NativeFrame, Slot, Transfer};
pub type Saved = Slot<[u128; 37]>;
pub type Frame = Slot<AlignedFrame>;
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

const _: () = assert!(size_of::<UserFrame>() == 152);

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
    /// The unique frame shape delivered by this provider’s native entry.
    type Capture: NativeFrame;

    fn masked() -> bool;
    fn external_vector(vector: u8) -> bool;
    fn early_idt() -> Descriptor;
    fn runtime_idt(storage: *mut TableStorage) -> Descriptor;

    /// # Safety
    /// The caller holds the admitted local processor and its exclusive controls.
    unsafe fn integer_user() -> bool;

    /// # Safety
    /// The masked local installer exclusively owns these disjoint resident
    /// tables and stacks. Keep the old GDT readable, stable and mapped.
    /// Reject only before the first hardware write. After it, either confirm
    /// the complete installation or invoke the permanent terminal path.
    unsafe fn install_tables(
        tables: &RuntimeTables,
        panic_word: usize,
        failed: fn() -> !,
    ) -> Option<InstalledTables>;

    /// # Safety
    /// Inspect only the original tables with their published layout.
    unsafe fn matches_tables(tables: &RuntimeTables, layout: InstalledTables) -> bool;

    /// # Safety
    /// Initialize the original early IDT once before any processor uses it.
    unsafe fn initialize_idt();

    /// # Safety
    /// The caller owns the original User and supervisor frames, checked
    /// mappings, live IST and anchor, and the exclusive syscall controls.
    unsafe fn step_user(frame: &mut UserFrame, anchor: usize, selectors: UserSelectors);
}

#[repr(C)]
pub struct ExecutionSet {
    dispatch: Dispatch,
    pub(crate) transfer: Transfer<Saved, Frame>,

    pub(crate) masked: fn() -> bool,
    pub(crate) external_vector: fn(u8) -> bool,
    pub(crate) early_idt: fn() -> Descriptor,
    pub(crate) runtime_idt: fn(*mut TableStorage) -> Descriptor,
    pub(crate) integer_user: unsafe fn() -> bool,
    pub(crate) profile_ready: unsafe fn(bool) -> bool,

    pub(crate) install_tables:
        unsafe fn(&RuntimeTables, usize, fn() -> !) -> Option<InstalledTables>,
    pub(crate) matches_tables: unsafe fn(&RuntimeTables, InstalledTables) -> bool,
    pub(crate) initialize_idt: unsafe fn(),
    pub(crate) step_user: unsafe fn(&mut UserFrame, usize, UserSelectors),
}

impl ExecutionSet {
    pub const DISPATCH: usize = offset_of!(Self, dispatch);

    pub const fn new<E: Execution>(dispatch: Dispatch) -> Self {
        Self {
            dispatch,
            transfer: Transfer::bind::<E::Capture>(),

            masked: E::masked,
            external_vector: E::external_vector,
            early_idt: E::early_idt,
            runtime_idt: E::runtime_idt,
            integer_user: E::integer_user,
            profile_ready: E::profile_ready,

            install_tables: E::install_tables,
            matches_tables: E::matches_tables,
            initialize_idt: E::initialize_idt,
            step_user: E::step_user,
        }
    }
}
