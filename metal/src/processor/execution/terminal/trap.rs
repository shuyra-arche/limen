//! Terminal diagnostics for early exceptions on major and minor CPUs.
use crate::boot::handoff::terminal_for_trap;
use crate::processor::executor::local::stack::Stack;
use core::sync::atomic::AtomicPtr;

use crate::processor::treaty::stack::EARLY_TERMINAL as BYTES;
const PAGE: usize = crate::memory::mmu::internal::PAGE_BYTES as usize;
#[repr(C, align(4096))]
struct Early {
    guard: [u8; PAGE],
    stack: Stack<BYTES>,
}
#[cfg_attr(
    limen_image = "elf",
    unsafe(link_section = ".bss.limen_early_terminal")
)]
static mut STACK: Early = Early {
    guard: [0; PAGE],
    stack: Stack::new(),
};

pub(crate) fn stack_range() -> core::ops::Range<usize> {
    let start = (&raw const STACK).addr() + PAGE;
    start..start + BYTES
}

// The image relocation arms the stack before any CPU can enter a vector,
// including traps during RV64 BSS initialization. Each vector atomically takes
// the pointer and leaves null. Only the winner can call Rust on this stack.
pub(crate) static TOP: AtomicPtr<u8> =
    AtomicPtr::new((&raw mut STACK).cast::<u8>().wrapping_add(PAGE + BYTES));

/// Assembly reads this word only from installed runtime vectors. Boot = 0,
/// Armed = aligned top, Claimed = 1. In particular a failed claim cannot
/// erase Boot or reopen a previously claimed stack.
#[repr(transparent)]
pub struct Secondary(core::sync::atomic::AtomicUsize);
pub static SECONDARY: Secondary = Secondary(core::sync::atomic::AtomicUsize::new(0));

/// # Safety
/// The original Major's stack and claim must remain mapped with identical
/// backing on every participating CPU. No prior frame, reference, or return
/// path may still use it. Only the original major handoff can call this.
pub unsafe fn arm_secondary(stack: core::ops::Range<usize>) -> bool {
    use core::sync::atomic::Ordering;
    stack.len() == crate::processor::treaty::stack::MAJOR
        && stack.end.is_multiple_of(16)
        && !stack.contains(&crate::processor::executor::local::stack_pointer())
        && SECONDARY
            .0
            .compare_exchange(0, stack.end, Ordering::Release, Ordering::Relaxed)
            .is_ok()
}

pub(crate) struct Trap {
    pub cause: usize,
    pub pc: usize,
    pub value: usize,
    pub stack: usize,
    pub status: usize,
}

impl Trap {
    pub(crate) fn report(self) -> ! {
        let Self {
            cause,
            pc,
            value,
            stack,
            status,
        } = self;
        // Handoff supplies the diagnostic capability valid for its original
        // entry, including traps before ordinary initialization.
        terminal_for_trap().reject(format_args!(
            "FAIL Limen boot trap: cause={cause:#x} pc={pc:#x} value={value:#x} stack={stack:#x} status={status:#x}\n"
        ))
    }

    #[cfg(target_arch = "riscv64")]
    pub(crate) fn report_local(self, panic_sp: usize) -> ! {
        let Self {
            cause,
            pc,
            value,
            stack,
            status,
        } = self;
        terminal_for_trap().reject(format_args!(
            "FAIL Limen local panic: cause={cause:#x} pc={pc:#x} value={value:#x} stack={stack:#x} status={status:#x} panic-sp={panic_sp:#x}\n"
        ))
    }
}
