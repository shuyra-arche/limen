use super::{HandoffImage, Image, MARK, PAGE, Tables, nest};
use core::{
    arch::{asm, global_asm},
    ptr,
};
pub(crate) use metal::memory::mmu::internal::aarch64::format::Format;
use metal::memory::mmu::internal::aarch64::{
    context::Controls,
    format::Root,
    installation::{admit_boot_upper, admit_inactive_upper},
};
use metal::memory::mmu::{
    internal::InternalFormat,
    treaty::{LeafAccess, LocalContext, Memory, SwitchError},
};
use metal::model::{PhysicalAddress, PhysicalRange};
use metal_aarch64::mmu::description::{Aarch64Mmu, Qualify};
use metal_aarch64::mmu::format::Descriptors;

pub(super) const HIGH: usize = 0xffff_0000_0000_0000;
const UPPER_FIELDS: u64 = 0xffbf << 16;
const UPPER_WALK: u64 = 0xb510 << 16;
const LOWER_SIZE: u64 = 0x3f;

pub(crate) struct Machine {
    original: Controls,
    lower: Format,
    upper: Format,
    depth: usize,
}

pub(super) fn branch(format: Format, address: PhysicalAddress) -> Option<u64> {
    format.branch(address)
}

impl Machine {
    pub(crate) fn current(processor: usize, image: &Image<'_>) -> Self {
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

    pub(crate) fn high(&self) -> Format {
        self.upper
    }

    pub(crate) fn roots(&self, tables: &mut Tables, image: &Image<'_>) -> (usize, usize) {
        let lower = tables.table();
        let upper = tables.table();
        image.retain(tables, self.lower, lower, self.depth);
        (lower, upper)
    }

    #[allow(dead_code)] // Production UEFI chooses its own low User leaves.
    pub(crate) fn low(&self) -> (Format, usize) {
        (self.lower, self.depth)
    }

    #[allow(dead_code)] // The production guest keeps its low construction stack.
    pub(crate) unsafe fn install_roots(&self, lower: usize, upper: usize) {
        let enabled = (self.original.tcr & !UPPER_FIELDS) | UPPER_WALK;
        unsafe {
            asm!(
                "dsb ish", "ic iallu", "dsb ish", "isb",
                "msr ttbr0_el1, {lower}", "msr ttbr1_el1, {upper}",
                "msr tcr_el1, {enabled}", "isb",
                "tlbi vmalle1is", "dsb ish", "isb",
                lower = in(reg) lower, upper = in(reg) upper,
                enabled = in(reg) enabled, options(nostack),
            );
        }
        let observed = unsafe { Controls::current() };
        assert_eq!(
            (observed.ttbr0 as usize, observed.ttbr1 as usize),
            (lower, upper)
        );
    }

    pub(super) fn prepare_read(&self, physical: usize) {
        unsafe { ptr::with_exposed_provenance_mut::<u64>(physical).write(0x4c696d656e) };
    }

    pub(crate) fn retain_window(&self, tables: &mut Tables, lower: usize, range: PhysicalRange) {
        if crate::LOWER_HANDOFF {
            // The isolated predecessor root remains readable through its
            // actual low view so the new owned root can borrow exactly slot 0.
            tables.map(
                self.lower,
                lower,
                self.depth,
                lower,
                lower,
                LeafAccess::ReadOnly,
            );
        }
        // The original low exception path uses exactly this UART register
        // range. Without a Device leaf the terminal path faults recursively.
        let io = uefi_fixture::terminal_registers();
        let first = io.start().get() as usize & !(PAGE - 1);
        let end = super::align_up(io.end().get() as usize);
        for page in (first..end).step_by(PAGE) {
            tables.map_with(
                self.lower,
                lower,
                self.depth,
                page,
                page,
                LeafAccess::ReadWrite,
                Memory::Device,
            );
        }
        let bits = 64 - (self.original.tcr & LOWER_SIZE);
        assert!(range.end().get() <= 1 << bits);
        for page in (range.start().get() as usize..range.end().get() as usize).step_by(PAGE) {
            tables.map(
                self.lower,
                lower,
                self.depth,
                page,
                page,
                LeafAccess::ReadWrite,
            );
        }
    }

    pub(super) unsafe fn enter(
        self,
        lower: usize,
        upper: usize,
        image: HandoffImage,
        plan: &mut nest::Plan,
    ) -> ! {
        assert_eq!(unsafe { Controls::current() }, self.original);
        let enabled = (self.original.tcr & !UPPER_FIELDS) | UPPER_WALK;
        unsafe {
            asm!(
                "msr daifset, #15",
                "mov x19, x7", "mov x20, sp", "mrs x22, vbar_el1",
                "dsb ish", "ic iallu", "dsb ish", "isb",
                "msr ttbr0_el1, x0", "isb", "tlbi vmalle1is", "dsb ish", "isb",
                "msr ttbr1_el1, x1", "msr tcr_el1, x5", "isb",
                "tlbi vmalle1is", "dsb ish", "isb",
                "br x6",
                in("x0") lower, in("x1") upper, in("x2") image.description, in("x3") image.expected,
                in("x4") image.base, in("x5") enabled, in("x6") HIGH,
                in("x7") nest::replace as *const (), in("x21") plan, options(noreturn),
            )
        }
    }
}

pub(super) fn internal(format: Format) -> InternalFormat {
    metal_aarch64::mmu::format::internal(format)
}

pub(super) fn admit_owned(processor: usize, lower: usize, upper: usize) -> LocalContext<'static> {
    let original = unsafe { Controls::current() };
    let wrong = Controls {
        ttbr1: 0,
        ..original
    };
    assert!(matches!(
        unsafe { admit_boot_upper(processor, wrong) },
        Err(SwitchError::Current)
    ));
    assert_eq!(original.ttbr0 as usize, lower);
    assert_eq!(original.ttbr1 as usize, upper);
    let (control, _) = unsafe { admit_boot_upper(processor, original) }
        .expect("actual early TTBR1 and the retained lower path");
    control
}

pub(super) fn check_owned(lower: usize, formal: usize) {
    let now = unsafe { Controls::current() };
    assert_eq!(now.ttbr0 as usize, lower);
    assert_eq!(now.ttbr1 as usize, formal);
}

pub(super) unsafe fn resume(lower: usize, formal: usize, image: HandoffImage) -> ! {
    check_owned(lower, formal);
    let tcr = unsafe { Controls::current() }.tcr;
    unsafe {
        asm!(
            "mov x19, #0", "br x6",
            in("x0") lower, in("x1") formal, in("x2") image.description, in("x3") image.expected,
            in("x4") image.base, in("x5") tcr, in("x6") HIGH, options(noreturn),
        )
    }
}

pub(super) fn place_lower_switch(physical_code: usize) {
    use metal::memory::mmu::internal::aarch64::installation::boot_lower_code;
    let section = (&raw const limen_m1_start).addr();
    let offset = (&raw const limen_m1_lower_slot).addr() - section;
    let vector = (&raw const limen_m1_vector).addr() - section;
    assert_eq!(offset, LOWER_SWITCH);
    assert!(offset + boot_lower_code().len() <= vector);
    // The writable preparation ends before the high page is published RX.
    unsafe {
        ptr::copy_nonoverlapping(
            boot_lower_code().as_ptr(),
            ptr::with_exposed_provenance_mut(physical_code + offset),
            boot_lower_code().len(),
        )
    };
}

pub(super) const LOWER_SWITCH: usize = 0x400;
pub(super) const VECTOR: usize = HIGH + 0x800;

/// Use the real retained high vector for one Lower read fault. The
/// original stack/vector are restored before leaving this native probe.
pub(super) unsafe fn expect_unmapped(address: usize) {
    let start = (&raw const limen_m1_start).addr();
    let entry = HIGH + ((&raw const limen_m1_lower_guard).addr() - start);
    let probe: extern "C" fn(usize) -> usize = unsafe { core::mem::transmute(entry) };
    assert_eq!(probe(address), 1);
}

unsafe extern "C" {
    static limen_m1_start: u8;
    static limen_m1_lower_slot: u8;
    static limen_m1_vector: u8;
    static limen_m1_lower_guard: u8;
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
    cbz x19, .Lcheck_preserved
    cbnz x10, .Lfail
    b .Lstack_ready
.Lcheck_preserved:
    cmp x10, x3
    b.ne .Lfail
.Lstack_ready:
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
    cbz x19, .Lformal

    // The first high witness cannot read the successor-only leaf.
    mov x15, #4
    add x14, x8, #9, lsl #12
    adr x16, .Learly_done
    ldr x17, [x14]
.Learly_done:
    cmp x13, #6
    b.ne .Lfail
    // The ordinary low entry and stack are valid even while replacement
    // disables TTBR1. The high stack/vector remain owned, not borrowed here.
    msr vbar_el1, x22
    isb
    mov sp, x20
    mov x0, x21
    blr x19
    b .Lfail

.Lformal:
    add x14, x8, #9, lsl #12
    ldr x10, [x14, {mark}]
    movz x11, #0x656e
    movk x11, #0x696d, lsl #16
    movk x11, #0x004c, lsl #32
    cmp x10, x11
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

    .globl limen_m1_lower_guard
limen_m1_lower_guard:
    mov x9, sp
    mrs x12, vbar_el1
    mov x8, {high}
    add x8, x8, #4, lsl #12
    sub x8, x8, #32
    mov sp, x8
    adr x8, .Lvectors
    msr vbar_el1, x8
    isb
    mov x13, #0
    mov x14, x0
    mov x15, #4
    adr x16, .Llower_guard_done
    ldr x17, [x14]
.Llower_guard_done:
    msr vbar_el1, x12
    isb
    mov sp, x9
    mov x0, x13
    ret

    .org limen_m1_start + 1024
    .globl limen_m1_lower_slot
limen_m1_lower_slot:
    .p2align 11
    .globl limen_m1_vector
limen_m1_vector:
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
    mark = const MARK,
);
