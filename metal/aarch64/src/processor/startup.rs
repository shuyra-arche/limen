//! Non-secure EL1 entry and native control inheritance.

use core::{
    arch::{asm, naked_asm},
    mem::offset_of,
};

use metal::{
    memory::mmu::arm::{El1Controls, El1Registers},
    processor::entry::arm::{
        MajorArrival, MajorEntry, MinorArrival, MinorEntry, MinorLayout, MinorRegisters, Startup,
        Vectors,
    },
};

use super::{local::AFFINITY_MASK, protection::ALL_EXCEPTIONS};
use crate::{cache, mmu::Translation};

const EL1: usize = 1 << 2;
const SP_EL1: usize = 1;
const DAIF_MASK: usize = ALL_EXCEPTIONS << 6;

pub struct El1Startup;

// Uses the Image's original launch layout and the physical affinity of this PE.
unsafe impl<L: MinorLayout> Startup<L> for El1Startup {
    const MAJOR: MajorEntry = major;
    const MINOR: MinorEntry = minor::<L>;

    unsafe fn capture(vectors: Vectors, arrive: MinorArrival) -> MinorRegisters {
        let translation = unsafe { Translation::controls() };
        let cpacr;
        unsafe { asm!("mrs {}, CPACR_EL1", out(reg) cpacr, options(nomem, nostack)) };
        MinorRegisters {
            translation,
            cpacr,
            vectors,
            arrive,
        }
    }

    unsafe fn clean_launch(start: *const u8, bytes: usize) {
        unsafe { cache::clean_to_coherency(start, bytes) };
    }

    fn masked_stack() -> bool {
        masked_stack()
    }

    fn vector() -> Option<usize> {
        if !at_el1() {
            return None;
        }
        let vector: usize;
        unsafe {
            asm!("mrs {}, VBAR_EL1", out(reg) vector, options(nostack, nomem, preserves_flags));
        }
        Some(vector)
    }
}

fn at_el1() -> bool {
    let level: usize;
    unsafe { asm!("mrs {}, CurrentEL", out(reg) level, options(nostack, nomem, preserves_flags)) };
    level == EL1
}

#[unsafe(naked)]
unsafe extern "C" fn major(
    _processor: usize,
    _input: *const (),
    _stack: usize,
    _material: *const (),
    _vectors: Vectors,
    _arrive: MajorArrival,
) -> ! {
    naked_asm!(
        "mrs x6, CurrentEL",
        "cmp x6, #{level}",
        "b.ne 2f",
        "msr daifset, #{exceptions}",
        "msr spsel, #{stack_select}",
        "msr tpidr_el1, xzr",
        "mov sp, x2",
        "msr vbar_el1, x4",
        "isb",
        "mov x16, x5",
        "br x16",
        "2: wfe",
        "b 2b",
        level = const EL1,
        exceptions = const ALL_EXCEPTIONS,
        stack_select = const SP_EL1,
    );
}

#[unsafe(naked)]
unsafe extern "C" fn minor<L: MinorLayout>(_slot: *const ()) -> ! {
    naked_asm!(
        "msr daifset, #{exceptions}",
        "mrs x2, CurrentEL",
        "cmp x2, #{level}",
        "b.ne 3f",
        "msr spsel, #{stack_select}",
        "msr tpidr_el1, xzr",
        "mov x1, x0",
        "mrs x0, mpidr_el1",
        "mov x2, #{affinity_low}",
        "movk x2, #{affinity_high}, lsl #32",
        "and x0, x0, x2",
        // No ordinary stack or non-atomic launch read before the acquire.
        "add x2, x1, #{state}",
        "ldar w3, [x2]",
        "cmp w3, #{published}",
        "b.ne 3f",
        "ldr x2, [x1, #{processor}]",
        "cmp x0, x2",
        "b.ne 3f",
        "mov x6, #{registers}",
        "add x6, x1, x6",
        "ldr x3, [x6, #{mair}]",
        "ldr x4, [x6, #{tcr}]",
        "msr mair_el1, x3",
        "msr tcr_el1, x4",
        "ldr x3, [x6, #{ttbr0}]",
        "ldr x4, [x6, #{ttbr1}]",
        "msr ttbr0_el1, x3",
        "msr ttbr1_el1, x4",
        "ldr x3, [x6, #{cpacr}]",
        "ldr x4, [x6, #{sctlr}]",
        "msr cpacr_el1, x3",
        "isb",
        "tlbi vmalle1",
        "dsb sy",
        "isb",
        "msr sctlr_el1, x4",
        "isb",
        "add x2, x1, #{state}",
        "2: ldaxr w3, [x2]",
        "cmp w3, #{published}",
        "b.ne 3f",
        "mov w4, #{entered}",
        "stxr w3, w4, [x2]",
        "cbnz w3, 2b",
        "ldr x2, [x1, #{stack}]",
        "mov sp, x2",
        "ldr x2, [x6, #{vectors}]",
        "msr vbar_el1, x2",
        "isb",
        "ldr x16, [x6, #{arrive}]",
        "br x16",
        "3: wfe",
        "b 3b",
        exceptions = const ALL_EXCEPTIONS,
        level = const EL1,
        stack_select = const SP_EL1,
        affinity_low = const (AFFINITY_MASK & 0xffff_ffff),
        affinity_high = const (AFFINITY_MASK >> 32),
        registers = const L::REGISTERS,
        processor = const L::PROCESSOR,
        stack = const L::STACK,
        state = const L::STATE,
        published = const L::PUBLISHED,
        entered = const L::ENTERED,
        mair = const offset_of!(MinorRegisters, translation) + offset_of!(El1Controls, mair),
        tcr = const offset_of!(MinorRegisters, translation) + offset_of!(El1Controls, tcr),
        ttbr0 = const offset_of!(MinorRegisters, translation) + offset_of!(El1Controls, ttbr0),
        ttbr1 = const offset_of!(MinorRegisters, translation) + offset_of!(El1Controls, ttbr1),
        cpacr = const offset_of!(MinorRegisters, cpacr),
        sctlr = const offset_of!(MinorRegisters, translation) + offset_of!(El1Controls, sctlr),
        vectors = const offset_of!(MinorRegisters, vectors),
        arrive = const offset_of!(MinorRegisters, arrive),
    )
}

pub(crate) fn masked_stack() -> bool {
    if !at_el1() {
        return false;
    }
    let (mask, select): (usize, usize);
    unsafe {
        asm!("mrs {}, DAIF", "mrs {}, SPSel", out(reg) mask, out(reg) select,
                 options(nostack, nomem, preserves_flags));
    }
    mask & DAIF_MASK == DAIF_MASK && select == SP_EL1
}
