//! The supervisor state required at the SBI major and HSM entry points.

use core::arch::{asm, naked_asm};
use metal::processor::entry::riscv64::{
    Entry, HartEntry, MinorLayout, Startup, StartupSet, TerminalSet,
};

#[doc(hidden)]
pub use metal::processor::entry::riscv64::TerminalSet as EntryTerminalSet;

unsafe extern "Rust" {
    static LIMEN_RISCV_STARTUP: StartupSet;
}

#[doc(hidden)]
#[macro_export]
macro_rules! __rv64_establish_supervisor {
    () => {
        r#"
        csrci sstatus, 2
        csrw sie, zero
        li t0, 0x6600
        csrc sstatus, t0
        .option push
        .option norelax
        la gp, __global_pointer$
        .option pop
        mv tp, zero
        "#
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __rv64_install_terminal {
    () => {
        r#"
        .option push
        .option norelax
        lla t0, LIMEN_RISCV_TERMINAL
        .option pop
        ld t1, {stack_top}(t0)
        csrw sscratch, t1
        ld t1, {vector}(t0)
        csrw stvec, t1
        "#
    };
}

/// Define the SBI Image's actual entry. The firmware holds other harts until
/// HSM start. The Image provides the linker bounds, TerminalSet and MajorArrival.
#[macro_export]
macro_rules! rv64_sbi_entry {
    () => {
        #[unsafe(naked)]
        #[unsafe(export_name = "_start")]
        #[unsafe(link_section = ".text._start")]
        unsafe extern "C" fn rv64_sbi_major(hart: usize, dtb: usize) -> ! {
            core::arch::naked_asm!(
                $crate::__rv64_establish_supervisor!(),
                "la sp, _major_stack_end",
                $crate::__rv64_install_terminal!(),
                // A terminal trap claims its stack and abandons this clear.
                // No normal stack access is valid until the loop finishes.
                "la t0, _bss_start",
                "la t1, _bss_end",
                "2: beq t0, t1, 3f",
                "sd zero, 0(t0)",
                "addi t0, t0, 8",
                "j 2b",
                "3: mv a2, sp",
                ".option push",
                ".option norelax",
                "lla t0, LIMEN_RISCV_MAJOR",
                ".option pop",
                "ld t0, 0(t0)",
                "jr t0",
                stack_top = const $crate::processor::startup::EntryTerminalSet::STACK_TOP,
                vector = const $crate::processor::startup::EntryTerminalSet::VECTOR,
            );
        }
    };
}

pub struct SupervisorStartup;

unsafe impl<L: MinorLayout> Startup<L> for SupervisorStartup {
    const MINOR: HartEntry = minor::<L>;

    fn status() -> usize {
        status()
    }

    fn observe() -> Entry {
        let (vector, scratch);
        unsafe {
            asm!(
                "csrr {vector}, stvec", "csrr {scratch}, sscratch",
                vector = out(reg) vector, scratch = out(reg) scratch,
                options(nomem, nostack),
            )
        };
        Entry { vector, scratch }
    }
}

#[unsafe(naked)]
unsafe extern "C" fn minor<L: MinorLayout>(hart: usize, descriptor: usize) -> ! {
    naked_asm!(
        crate::__rv64_establish_supervisor!(),
        crate::__rv64_install_terminal!(),
        // Acquire the published descriptor before reading its stack address.
        "addi t0, a1, {state}",
        "li t1, {published}",
        "li t2, {entered}",
        "lw t3, (t0)",
        "fence r, rw",
        "bne t3, t1, 3f",
        "ld t3, {hart}(a1)",
        "bne a0, t3, 3f",
        "2: lr.w.aq t3, (t0)",
        "bne t3, t1, 3f",
        "sc.w t3, t2, (t0)",
        "bnez t3, 2b",
        "ld t1,{root}(a1)",
        "beqz t1,4f",
        "sfence.vma",
        "csrw satp,t1",
        "sfence.vma",
        "fence.i",
        "csrr t2,satp",
        "bne t1,t2,3f",
        "4: ld sp, {stack}(a1)",
        ".option push",
        ".option norelax",
        "lla t0, {startup}",
        ".option pop",
        "ld t0, {arrive}(t0)",
        "jr t0",
        "3: wfi",
        "j 3b",
        stack_top = const TerminalSet::STACK_TOP,
        vector = const TerminalSet::VECTOR,
        state = const L::STATE,
        published = const L::PUBLISHED,
        entered = const L::ENTERED,
        hart = const L::PROCESSOR,
        stack = const L::STACK,
        root = const L::ROOT,
        startup = sym LIMEN_RISCV_STARTUP,
        arrive = const StartupSet::ARRIVE,
    );
}

pub(crate) fn status() -> usize {
    let bits;
    unsafe { asm!("csrr {}, sstatus", out(reg) bits, options(nomem, nostack)) };
    bits
}
