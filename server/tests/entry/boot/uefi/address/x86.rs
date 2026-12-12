use super::{GUARD, HandoffImage, Image, MARK, PAGE, READ, ROOT_ONLY, TOP, Tables, VALUE, nest};
use core::{
    arch::{asm, global_asm},
    ptr,
};
pub(crate) use metal::memory::mmu::internal::x86_64::format::Format;
use metal::memory::mmu::{
    internal::{
        InternalFormat,
        x86_64::{context::Controls, installation::admit_root},
    },
    treaty::{LeafAccess, LocalContext, Privilege},
};
use metal::model::{PhysicalAddress, PhysicalRange};
use metal_x86_64::mmu::format::Descriptors;

pub(super) const HIGH: usize = 0xffff_8000_0000_0000;

#[repr(C, packed)]
struct Register {
    limit: u16,
    base: usize,
}

pub(crate) struct Machine {
    format: Format,
    original: Controls,
    gdt: Register,
    idt: Register,
    cs: u16,
}

pub(super) fn branch(format: Format, address: PhysicalAddress) -> Option<u64> {
    format.branch(address, Privilege::Kernel)
}

impl Machine {
    pub(crate) fn current(processor: usize, image: &Image<'_>) -> Self {
        let (control, format) = unsafe { admit_root(processor) }.expect("native four-level root");
        drop(control);
        let original = unsafe { Controls::current() };
        let mut idt = Register { limit: 0, base: 0 };
        let mut gdt = Register { limit: 0, base: 0 };
        let cs;
        unsafe {
            asm!(
                "sidt [{idt}]", "sgdt [{gdt}]", "mov {cs:x}, cs",
                idt = in(reg) &mut idt, gdt = in(reg) &mut gdt, cs = out(reg) cs,
                options(nostack, preserves_flags),
            )
        };
        assert!(image.contains(idt.base) && image.contains(idt.base + usize::from(idt.limit)));
        assert!(cs & 7 == 0 && cs != 0);
        Self {
            format,
            original,
            gdt,
            idt,
            cs,
        }
    }

    pub(crate) fn high(&self) -> Format {
        self.format
    }

    #[allow(dead_code)] // The production guest builds independent construction roots.
    pub(crate) fn low(&self) -> (Format, usize) {
        (self.format, 4)
    }

    pub(crate) fn roots(&self, tables: &mut Tables, image: &Image<'_>) -> (usize, usize) {
        let root = tables.table();
        image.retain(tables, self.format, root, 4);
        // The original segment descriptors still serve exception delivery.
        let gdt = self.gdt.base;
        let end = gdt.checked_add(usize::from(self.gdt.limit)).unwrap();
        for page in ((gdt & !(PAGE - 1))..=(end & !(PAGE - 1))).step_by(PAGE) {
            if !image.contains(page) {
                tables.map(self.format, root, 4, page, page, LeafAccess::ReadWrite);
            }
        }
        (root, root)
    }

    #[allow(dead_code)] // The production guest keeps its low construction stack.
    pub(crate) unsafe fn install_roots(&self, lower: usize, upper: usize) {
        assert_eq!(lower, upper);
        unsafe { asm!("mfence", "mov cr3, {}", in(reg) upper, options(nostack, preserves_flags)) };
        assert_eq!(unsafe { Controls::current() }.cr3, upper);
    }

    pub(super) fn prepare_read(&self, physical: usize) {
        let offset = offset(&raw const limen_m1_fault);
        let vector = HIGH + offset;
        let table = READ + 16;
        let gate = [
            vector as u16,
            self.cs,
            0x8e00,
            (vector >> 16) as u16,
            (vector >> 32) as u16,
            (vector >> 48) as u16,
            0,
            0,
        ];
        unsafe {
            ptr::with_exposed_provenance_mut::<Register>(physical).write(Register {
                limit: 15 * 16 - 1,
                base: table,
            });
            ptr::with_exposed_provenance_mut::<[u16; 8]>(physical + 16 + 14 * 16).write(gate);
        }
    }

    pub(crate) fn retain_window(&self, tables: &mut Tables, lower: usize, range: PhysicalRange) {
        // The real M1 predecessor's PML4 is readable through its own
        // retained lower view while the formal owner borrows slot zero.
        tables.map(self.format, lower, 4, lower, lower, LeafAccess::ReadOnly);
        assert!(range.end().get() < 1 << 39);
        for page in (range.start().get() as usize..range.end().get() as usize).step_by(PAGE) {
            tables.map(self.format, lower, 4, page, page, LeafAccess::ReadWrite);
        }
    }

    pub(super) unsafe fn enter(
        self,
        lower: usize,
        upper: usize,
        image: HandoffImage,
        plan: &mut nest::Plan,
    ) -> ! {
        assert_eq!(lower, upper);
        assert_ne!(upper, self.original.cr3);
        assert_eq!(unsafe { Controls::current() }, self.original);
        unsafe {
            asm!(
                "cli", "mov r13, rsp", "mov cr3, r8", "jmp rax",
                in("rax") HIGH, in("r8") upper, in("r9") image.description,
                in("r10") image.expected, in("r11") image.base,
                in("r12") nest::replace as *const (), in("r14") plan,
                in("r15") &raw const self.idt, options(noreturn),
            )
        }
    }
}

pub(super) fn internal(format: Format) -> InternalFormat {
    metal_x86_64::mmu::format::internal(format)
}

pub(super) fn admit_owned(processor: usize, lower: usize, upper: usize) -> LocalContext<'static> {
    let (control, _) =
        unsafe { admit_root(processor) }.expect("actual admitted Major at the low splice");
    assert_eq!(lower, upper);
    assert_eq!(unsafe { Controls::current() }.cr3, upper);
    control
}

pub(super) fn check_owned(_: usize, formal: usize) {
    assert_eq!(unsafe { Controls::current() }.cr3, formal);
}

pub(super) unsafe fn resume(lower: usize, formal: usize, image: HandoffImage) -> ! {
    check_owned(lower, formal);
    unsafe {
        asm!(
            "xor r12d, r12d", "jmp rax",
            in("rax") HIGH, in("r8") formal, in("r9") image.description,
            in("r10") image.expected, in("r11") image.base, options(noreturn),
        )
    }
}

/// Probe with the retained fixture IDT, then restore the original native
/// entry before any scheduler setup. The high code checks CR2 and the
/// supervisor non-present read error code in the exact exception gate.
pub(super) unsafe fn expect_unmapped(address: usize) {
    let entry = HIGH + offset(&raw const limen_m3_guard);
    let probe: extern "win64" fn(usize) -> usize = unsafe { core::mem::transmute(entry) };
    assert_eq!(probe(address), 1);
}

unsafe extern "C" {
    static limen_m1_start: u8;
    static limen_m1_fault: u8;
    static limen_m3_guard: u8;
    static limen_m1_end: u8;
}

fn offset(address: *const u8) -> usize {
    core::hint::black_box(address.addr()) - (&raw const limen_m1_start).addr()
}

pub(super) fn code() -> &'static [u8] {
    unsafe {
        core::slice::from_raw_parts(&raw const limen_m1_start, offset(&raw const limen_m1_end))
    }
}

global_asm!(
    r#"
    .text
    .globl limen_m1_start
limen_m1_start:
.Lstart:
    mov rsp, {top}
    mov rax, {read}
    lidt [rax]
    mov rax, cr3
    cmp rax, r8
    jne .Lfail
    lea rax, [rip + .Lstart]
    mov rcx, {high}
    cmp rax, rcx
    jne .Lfail
    sidt [rsp - 16]
    mov rax, {idt}
    cmp qword ptr [rsp - 14], rax
    jne .Lfail
    test r12, r12
    jz .Lcheck_preserved
    cmp qword ptr [rsp - 256], 0
    jne .Lfail
    jmp .Lstack_ready
.Lcheck_preserved:
    cmp [rsp - 256], r10
    jne .Lfail
.Lstack_ready:
    mov rax, [r9]
    cmp rax, r10
    jne .Lfail
    mov [rsp - 256], rax
    cmp [rsp - 256], rax
    jne .Lfail

    xor ebx, ebx
    xor esi, esi
    mov rdx, {guard}
    lea rdi, [rip + .Lguard_done]
    mov rax, [rdx]
.Lguard_done:
    cmp ebx, 1
    jne .Lfail
    mov rdx, r11
    lea rdi, [rip + .Lalias_done]
    mov rax, [rdx]
.Lalias_done:
    cmp ebx, 2
    jne .Lfail
    mov rdx, {private}
    lea rdi, [rip + .Lprivate_done]
    mov rax, [rdx]
.Lprivate_done:
    cmp ebx, 3
    jne .Lfail
    mov esi, 3
    mov rdx, r9
    lea rdi, [rip + .Ldescription_done]
    mov [rdx], r10
.Ldescription_done:
    cmp ebx, 4
    jne .Lfail
    mov rdx, {read}
    lea rdi, [rip + .Limage_done]
    mov [rdx], r10
.Limage_done:
    cmp ebx, 5
    jne .Lfail
    test r12, r12
    jz .Lformal

    // Old root: this extra supervisor leaf must still be absent.
    xor esi, esi
    mov rdx, {root_only}
    lea rdi, [rip + .Learly_done]
    mov rax, [rdx]
.Learly_done:
    cmp ebx, 6
    jne .Lfail
    // Restore the exact original ordinary entry before calling Rust.
    lidt [r15]
    mov rsp, r13
    and rsp, -16
    sub rsp, 32
    mov rcx, r14
    call r12
    jmp .Lfail

.Lformal:
    mov rdx, {root_mark}
    mov rax, {value}
    cmp [rdx], rax
    jne .Lfail
    mov eax, 0x30
    jmp .Lexit
.Lfail:
    mov eax, 0x31
.Lexit:
    mov dx, 0xf4
    out dx, eax
1:  hlt
    jmp 1b

    .globl limen_m1_fault
limen_m1_fault:
    cmp [rsp], rsi
    jne .Lfail
    mov rcx, cr2
    cmp rcx, rdx
    jne .Lfail
    mov [rsp + 8], rdi
    add rsp, 8
    inc ebx
    iretq

    .globl limen_m3_guard
limen_m3_guard:
    push rbx
    push rsi
    push rdi
    sub rsp, 16
    sidt [rsp]
    mov rax, {read}
    lidt [rax]
    xor ebx, ebx
    xor esi, esi
    mov rdx, rcx
    lea rdi, [rip + .Lstack_guard_done]
    mov rax, [rdx]
.Lstack_guard_done:
    lidt [rsp]
    mov eax, ebx
    add rsp, 16
    pop rdi
    pop rsi
    pop rbx
    ret

    .globl limen_m1_end
limen_m1_end:
"#,
    high = const HIGH, top = const TOP, read = const READ, idt = const READ + 16, guard = const GUARD, root_only = const ROOT_ONLY, root_mark = const ROOT_ONLY + MARK, value = const VALUE, private = const nest::PRIVATE,
);
