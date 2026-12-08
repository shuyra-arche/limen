use super::{GUARD, Image, PAGE, READ, TOP, Tables};
use core::{
    arch::{asm, global_asm},
    ptr,
};
pub(super) use limen_server::metal::memory::mmu::internal::x86_64::format::Format;
use limen_server::metal::memory::mmu::{
    internal::x86_64::{context::Controls, installation::admit_root},
    treaty::{LeafAccess, Privilege},
};
use limen_treaty::model::PhysicalAddress;

pub(super) const HIGH: usize = 0xffff_8000_0000_0000;

#[repr(C, packed)]
struct Register {
    limit: u16,
    base: usize,
}

pub(super) struct Machine {
    format: Format,
    original: Controls,
    gdt: Register,
    cs: u16,
}

pub(super) fn branch(format: Format, address: PhysicalAddress) -> Option<u64> {
    format.branch(address, Privilege::Kernel)
}

impl Machine {
    pub(super) fn current(processor: usize, image: &Image<'_>) -> Self {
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
            cs,
        }
    }

    pub(super) fn high(&self) -> Format {
        self.format
    }

    pub(super) fn roots(&self, tables: &mut Tables, image: &Image<'_>) -> (usize, usize) {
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

    pub(super) unsafe fn enter(
        self,
        lower: usize,
        upper: usize,
        description: usize,
        expected: u64,
        missing: usize,
    ) -> ! {
        assert_eq!(lower, upper);
        assert_ne!(upper, self.original.cr3);
        assert_eq!(unsafe { Controls::current() }, self.original);
        unsafe {
            asm!(
                "cli", "mov cr3, r8", "jmp rax",
                in("rax") HIGH, in("r8") upper, in("r9") description, in("r10") expected,
                in("r11") missing, options(noreturn),
            )
        }
    }
}

unsafe extern "C" {
    static limen_m1_start: u8;
    static limen_m1_fault: u8;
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
    cmp qword ptr [rsp - 32], 0
    jne .Lfail
    mov rax, [r9]
    cmp rax, r10
    jne .Lfail
    mov [rsp - 32], rax
    cmp [rsp - 32], rax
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
    mov edx, 0x400000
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

    .globl limen_m1_end
limen_m1_end:
"#,
    high = const HIGH, top = const TOP, read = const READ, idt = const READ + 16, guard = const GUARD,
);
