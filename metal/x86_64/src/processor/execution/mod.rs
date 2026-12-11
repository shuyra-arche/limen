//! Win64 transfer, IRQ state and bounded User execution for long mode.

use core::arch::{asm, x86_64::__cpuid_count};
use metal::processor::{
    entry::x86_64::{Descriptor, Vector},
    execution::x86_64::{
        Entry, Execution, ExecutionSet, Frame, ProfileControls, Saved, StartStack, Switch,
        UserFrame, UserSelectors,
    },
};

mod continuation;
mod cooperative;
mod irq;
mod user;

unsafe extern "Rust" {
    static LIMEN_X86_EXECUTION: ExecutionSet;
}

pub struct LongModeExecution;

unsafe impl Execution for LongModeExecution {
    const SWITCH: Switch = cooperative::switch;
    const START_STACK: StartStack = cooperative::start_stack;
    const IRQ_VECTOR: Vector = irq::vector;

    fn initial(stack: usize, entry: Entry) -> Saved {
        continuation::initial(stack, entry)
    }

    fn flags() -> usize {
        let flags;
        unsafe { asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
        flags
    }

    fn task_selector() -> u16 {
        let task: u16;
        unsafe { asm!("str {:x}", out(reg) task, options(nostack, nomem, preserves_flags)) };
        task
    }

    fn user_fault_vector(vector: u8) -> usize {
        user::fault_vector(vector)
    }

    fn cpuid(leaf: u32, subleaf: u32) -> [u32; 4] {
        let result = __cpuid_count(leaf, subleaf);
        [result.eax, result.ebx, result.ecx, result.edx]
    }

    unsafe fn controls() -> ProfileControls {
        let (cr0, cr4, flags);
        unsafe {
            asm!(
                "mov {}, cr0", "mov {}, cr4", "pushfq", "pop {}",
                out(reg) cr0, out(reg) cr4, out(reg) flags,
            )
        };
        ProfileControls { cr0, cr4, flags }
    }

    unsafe fn xcr0() -> u64 {
        let (low, high): (u32, u32);
        unsafe {
            asm!(
                "xgetbv", in("ecx") 0u32, out("eax") low, out("edx") high,
                options(nomem, nostack, preserves_flags),
            )
        };
        u64::from(high) << 32 | u64::from(low)
    }

    unsafe fn xss() -> u64 {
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

    unsafe fn integer_user() -> bool {
        unsafe { user::controls_valid() }
    }

    unsafe fn resume(frame: &Frame, outgoing: *mut Saved) {
        unsafe { continuation::resume(frame, outgoing) };
    }

    unsafe fn install_task(gdt: Descriptor, task: u16) {
        unsafe {
            asm!(
                "lgdt [{table}]", "ltr {task:x}",
                table = in(reg) &gdt, task = in(reg) task, options(nostack, preserves_flags),
            )
        };
    }

    unsafe fn step_user(frame: &mut UserFrame, anchor: usize, selectors: UserSelectors) {
        unsafe { user::step(frame, anchor, selectors) };
    }
}
