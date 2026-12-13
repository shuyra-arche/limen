//! Win64 transfer, IRQ state and bounded User execution for long mode.

mod layout;
mod profile;
use core::arch::{asm, x86_64::__cpuid_count};
pub use layout::{Frame, Saved};
use metal::processor::execution::{NativeFrame, NativeSwitch};
use metal::processor::{description::x86_64::status, execution::x86_64::FXSAVE_BYTES};
use metal::processor::{
    entry::x86_64::Descriptor,
    execution::x86_64::{
        Entry, Execution, ExecutionSet, InstalledTables, RuntimeTables, TableStorage, UserFrame,
        UserSelectors,
    },
};

mod continuation;
mod cooperative;
mod irq;
mod tables;
mod user;

unsafe extern "Rust" {
    static LIMEN_X86_EXECUTION: ExecutionSet;
}

pub struct LongModeExecution;

unsafe impl Execution for LongModeExecution {
    unsafe fn profile_ready(interrupt: bool) -> bool {
        profile::Observation::read().is_some_and(|p| {
            (!interrupt || (!p.flags.nested_task() && !p.flags.virtual_8086())) && p.ready()
        })
    }
    type Capture = Frame;
    type User = user::Registers;

    fn masked() -> bool {
        status::Flags::from_bits(super::flags()).interrupts_masked()
    }
    fn external_vector(vector: u8) -> bool {
        tables::external(vector)
    }
    fn early_idt() -> Descriptor {
        tables::early()
    }
    fn runtime_idt(storage: *mut TableStorage) -> Descriptor {
        tables::entry(storage)
    }

    unsafe fn integer_user() -> bool {
        unsafe { user::controls_valid() }
    }

    unsafe fn install_tables(
        storage: &RuntimeTables,
        panic_word: usize,
        failed: fn() -> !,
    ) -> Option<InstalledTables> {
        unsafe { tables::install(storage, panic_word, failed) }
    }
    unsafe fn matches_tables(storage: &RuntimeTables, layout: InstalledTables) -> bool {
        unsafe { tables::matches(storage, layout) }
    }
    unsafe fn initialize_idt() {
        unsafe { tables::initialize() }
    }
    unsafe fn step_user(frame: &mut UserFrame, anchor: usize, selectors: UserSelectors) {
        unsafe { user::step(frame, anchor, selectors) };
    }
}

/// Actual processor controls before selecting an execution save profile.
pub(crate) struct ProfileControls {
    pub(crate) cr0: usize,
    pub(crate) cr4: usize,
    pub(crate) flags: usize,
}
impl LongModeExecution {
    pub(crate) fn task_selector() -> u16 {
        let task: u16;
        unsafe { asm!("str {:x}", out(reg) task, options(nostack, nomem, preserves_flags)) };
        task
    }
    pub(crate) fn user_fault_vector(vector: u8) -> usize {
        user::fault_vector(vector)
    }
    pub(crate) fn cpuid(leaf: u32, subleaf: u32) -> [u32; 4] {
        let result = __cpuid_count(leaf, subleaf);
        [result.eax, result.ebx, result.ecx, result.edx]
    }
    /// # Safety
    /// Observe the original admitted ring-zero processor.
    pub(crate) unsafe fn controls() -> ProfileControls {
        let (cr0, cr4, flags);
        unsafe {
            asm!(
                "mov {}, cr0", "mov {}, cr4", "pushfq", "pop {}",
                out(reg) cr0, out(reg) cr4, out(reg) flags,
            )
        };
        ProfileControls { cr0, cr4, flags }
    }
    /// # Safety
    /// The original processor has XSAVE enabled and permits XGETBV.
    pub(crate) unsafe fn xcr0() -> u64 {
        let (low, high): (u32, u32);
        unsafe {
            asm!(
                "xgetbv", in("ecx") 0u32, out("eax") low, out("edx") high,
                options(nomem, nostack, preserves_flags),
            )
        };
        u64::from(high) << 32 | u64::from(low)
    }
    /// # Safety
    /// The original processor has the supervisor XSAVE capability.
    pub(crate) unsafe fn xss() -> u64 {
        const IA32_XSS: u32 = 0xda0;
        let (low, high): (u32, u32);
        unsafe {
            asm!(
                "rdmsr", in("ecx") IA32_XSS, out("eax") low, out("edx") high,
                options(nomem, nostack, preserves_flags),
            )
        };
        u64::from(high) << 32 | u64::from(low)
    }
    /// # Safety
    /// The caller holds the masked processor and the initialized GDT/TSS
    /// storage. Its original IDT selectors must remain valid.
    pub(crate) unsafe fn install_task(gdt: Descriptor, task: u16) {
        unsafe {
            asm!(
                "lgdt [{table}]", "ltr {task:x}",
                table = in(reg) &gdt, task = in(reg) task, options(nostack, preserves_flags),
            )
        };
    }
}

unsafe impl NativeSwitch for Saved {
    const PAIRED_CONTEXT: bool = false;
    const FUNDED_PEER: bool = false;
    fn initial(stack: usize, entry: Entry) -> Saved {
        continuation::initial(stack, entry)
    }
    unsafe fn switch(outgoing: *mut Self, incoming: *const Self, argument: *const ()) {
        unsafe { cooperative::switch(outgoing, incoming, argument) }
    }
    unsafe fn start_stack(stack: usize, entry: Entry, argument: *const ()) -> ! {
        unsafe { cooperative::start_stack(stack, entry, argument) }
    }
}
unsafe impl NativeFrame for Frame {
    type Saved = Saved;
    const PAGE_FAULT: bool = false;
    fn admitted(&self) -> bool {
        let flags = status::Flags::from_bits(self.flags);
        status::CodeSelector::from_bits(self.cs as u16).ring_zero()
            && !flags.nested_task()
            && !flags.virtual_8086()
    }
    fn instruction(&self) -> usize {
        self.rip
    }
    fn valid_for(&self, span: &core::ops::Range<usize>) -> bool {
        let flags = status::Flags::from_bits(self.flags);
        status::CodeSelector::from_bits(self.cs as u16).ring_zero()
            && !flags.nested_task()
            && !flags.virtual_8086()
            && !flags.trap_enabled()
            && self.rsp != 0
            && span.contains(&self.rip)
    }
    /// Replace a captured state with an already authorized dispatcher.
    ///
    /// # Safety
    /// The caller owns the frame and original saved dispatcher. The old
    /// asynchronous state is retained or its abandonment is authorized.
    unsafe fn return_to(&mut self, saved: &Saved) {
        const DISPATCHER_FLAGS: usize = (1 << 8) | (1 << 9) | (1 << 10) | (1 << 16);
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
    unsafe fn resume(&self, outgoing: *mut Saved) {
        unsafe { continuation::resume(self, outgoing) };
    }
}
