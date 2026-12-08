use super::{Image, Tables};
use core::{
    arch::{asm, global_asm},
    ptr,
};
pub(super) use limen_server::metal::memory::mmu::internal::aarch64::format::Format;
use limen_server::metal::memory::mmu::internal::aarch64::{
    context::Controls, description::Aarch64Mmu, format::Root, installation::admit_inactive_upper,
};
use limen_treaty::model::PhysicalAddress;

pub(super) const HIGH: usize = 0xffff_0000_0000_0000;
const UPPER_FIELDS: u64 = 0xffbf << 16;
const UPPER_WALK: u64 = 0xb510 << 16;
const LOWER_SIZE: u64 = 0x3f;

pub(super) struct Machine {
    original: Controls,
    lower: Format,
    upper: Format,
    depth: usize,
}

pub(super) fn branch(format: Format, address: PhysicalAddress) -> Option<u64> {
    format.branch(address)
}

impl Machine {
    pub(super) fn current(processor: usize, image: &Image<'_>) -> Self {
        let (control, upper) = unsafe { admit_inactive_upper(processor) }
            .expect("original EL1 with inactive upper root");
        drop(control);
        let original = unsafe { Controls::current() };
        let (features, vector, select): (u64, usize, usize);
        unsafe {
            asm!(
                "mrs {0}, id_aa64mmfr0_el1", "mrs {1}, vbar_el1", "mrs {2}, spsel",
                out(reg) features, out(reg) vector, out(reg) select, options(nostack, nomem),
            )
        };
        assert!(select == 1 && image.contains(vector) && image.contains(vector + 2047));
        let bits = 64 - (original.tcr & LOWER_SIZE);
        let depth = (bits as usize - 12).div_ceil(9);
        assert!((3..=4).contains(&depth) && bits <= 48);
        assert!((image.start + image.bytes.len() - 1) >> bits == 0);
        // The firmware T0SZ determines the number of levels; 48-bit format
        // here supplies only the identical 4 KiB descriptor encoding.
        let lower = Controls {
            tcr: (original.tcr & !LOWER_SIZE) | 16,
            ..original
        }
        .format(Root::Lower, Aarch64Mmu::describe(features))
        .expect("original lower granule, attributes and walk controls");
        Self {
            original,
            lower,
            upper,
            depth,
        }
    }

    pub(super) fn high(&self) -> Format {
        self.upper
    }

    pub(super) fn roots(&self, tables: &mut Tables, image: &Image<'_>) -> (usize, usize) {
        let lower = tables.table();
        let upper = tables.table();
        image.retain(tables, self.lower, lower, self.depth);
        (lower, upper)
    }

    pub(super) fn prepare_read(&self, physical: usize) {
        unsafe { ptr::with_exposed_provenance_mut::<u64>(physical).write(0x4c696d656e) };
    }

    pub(super) unsafe fn enter(
        self,
        lower: usize,
        upper: usize,
        description: usize,
        expected: u64,
        missing: usize,
    ) -> ! {
        assert_eq!(unsafe { Controls::current() }, self.original);
        let enabled = (self.original.tcr & !UPPER_FIELDS) | UPPER_WALK;
        unsafe {
            asm!(
                "msr daifset, #15",
                // Make the copy visible to instruction fetch on the admitted PE.
                "dsb ish", "ic iallu", "dsb ish", "isb",
                // The lower trampoline and its exception path retain their exact
                // addresses. Drop the inherited writable aliases before enabling
                // or entering the independently prepared upper root.
                "msr ttbr0_el1, x0", "isb", "tlbi vmalle1is", "dsb ish", "isb",
                "msr ttbr1_el1, x1", "msr tcr_el1, x5", "isb",
                "tlbi vmalle1is", "dsb ish", "isb",
                "br x6",
                in("x0") lower, in("x1") upper, in("x2") description, in("x3") expected,
                in("x4") missing, in("x5") enabled, in("x6") HIGH, options(noreturn),
            )
        }
    }
}

unsafe extern "C" {
    static limen_m1_start: u8;
    static limen_m1_end: u8;
}

pub(super) fn code() -> &'static [u8] {
    let start = &raw const limen_m1_start;
    let end = core::hint::black_box((&raw const limen_m1_end).addr());
    unsafe { core::slice::from_raw_parts(start, end - start.addr()) }
}

global_asm!(
    r#"
    .text
    .p2align 11
    .globl limen_m1_start
limen_m1_start:
.Lstart:
    mov x8, {high}
    add x9, x8, #4, lsl #12
    mov sp, x9
    adr x9, .Lvectors
    msr vbar_el1, x9
    isb
    mrs x10, vbar_el1
    cmp x10, x9
    b.ne .Lfail
    adr x10, .Lstart
    cmp x10, x8
    b.ne .Lfail
    mrs x10, ttbr0_el1
    cmp x10, x0
    b.ne .Lfail
    mrs x10, ttbr1_el1
    cmp x10, x1
    b.ne .Lfail
    mrs x10, tcr_el1
    cmp x10, x5
    b.ne .Lfail
    ldur x10, [sp, #-8]
    cbnz x10, .Lfail
    ldr x10, [x2]
    cmp x10, x3
    b.ne .Lfail
    stur x10, [sp, #-8]
    ldur x11, [sp, #-8]
    cmp x10, x11
    b.ne .Lfail
    add x12, x8, #1, lsl #12
    ldr x10, [x12]
    movz x11, #0x656e
    movk x11, #0x696d, lsl #16
    movk x11, #0x004c, lsl #32
    cmp x10, x11
    b.ne .Lfail

    mov x13, #0
    mov x15, #4                  // translation fault, read
    add x14, x8, #2, lsl #12
    adr x16, .Lguard_done
    ldr x17, [x14]
.Lguard_done:
    cmp x13, #1
    b.ne .Lfail
    mov x14, x4
    adr x16, .Lalias_done
    ldr x17, [x14]
.Lalias_done:
    cmp x13, #2
    b.ne .Lfail
    mov x14, #0x400000
    adr x16, .Lprivate_done
    ldr x17, [x14]
.Lprivate_done:
    cmp x13, #3
    b.ne .Lfail
    mov x15, #0x4c               // permission fault, write
    mov x14, x2
    adr x16, .Ldescription_done
    str x3, [x14]
.Ldescription_done:
    cmp x13, #4
    b.ne .Lfail
    mov x14, x12
    adr x16, .Limage_done
    str x3, [x14]
.Limage_done:
    cmp x13, #5
    b.ne .Lfail
    mov x9, #97
    b .Lexit
.Lfail:
    mov x9, #99
.Lexit:
    mov x0, #0x20
    mov x10, #0x26
    movk x10, #0x2, lsl #16
    stp x10, x9, [sp, #-16]!
    mov x1, sp
    hlt #0xf000
1:  wfi
    b 1b

.Lfault:
    mrs x10, esr_el1
    ubfx x11, x10, #26, #6
    cmp x11, #0x25
    b.ne .Lfail
    and x10, x10, #0x7c
    cmp x10, x15
    b.ne .Lfail
    mrs x10, far_el1
    cmp x10, x14
    b.ne .Lfail
    add x13, x13, #1
    msr elr_el1, x16
    eret

    .p2align 11
.Lvectors:
    .rept 4
    b .Lfail
    .p2align 7
    .endr
    b .Lfault                    // current EL, using SP_EL1, synchronous
    .p2align 7
    .rept 11
    b .Lfail
    .p2align 7
    .endr
    .globl limen_m1_end
limen_m1_end:
"#,
    high = const HIGH,
);
