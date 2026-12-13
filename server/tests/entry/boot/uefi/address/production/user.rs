//! Position-independent first User program copied into private RX pages.

use super::{
    PAGE,
    scenario::{CLOCK_DOMAIN, USER_RETURN},
};
use core::{arch::global_asm, ptr};
use metal::{memory::mmu::treaty::LeafAccess, processor::treaty::user::Image};

const TEXT: usize = 2 << 39;
const STACK: usize = TEXT + 2 * PAGE;
const DATA: usize = TEXT + (1 << 21);
const MANIFEST: usize = DATA + PAGE;

pub(super) const fn image() -> Image {
    Image {
        entry: TEXT,
        stack: STACK + PAGE,
        arguments: DATA,
        argument_count: 2,
        executable: (TEXT, TEXT + PAGE),
        writable_stack: (STACK, STACK + PAGE),
        readonly: (DATA, MANIFEST + PAGE),
    }
}

pub(super) fn leaves(base: usize) -> [(usize, usize, LeafAccess); 4] {
    [
        (TEXT, base, LeafAccess::ReadExecute),
        (STACK, base + PAGE, LeafAccess::ReadWrite),
        (DATA, base + 2 * PAGE, LeafAccess::ReadOnly),
        (MANIFEST, base + 3 * PAGE, LeafAccess::ReadOnly),
    ]
}

unsafe extern "C" {
    static limen_uefi_user_start: u8;
    static limen_uefi_user_end: u8;
}

pub(super) unsafe fn install(physical: usize) {
    let start = &raw const limen_uefi_user_start;
    let len = (&raw const limen_uefi_user_end).addr() - start.addr();
    assert!(len != 0 && len <= PAGE);
    unsafe {
        ptr::copy_nonoverlapping(start, ptr::with_exposed_provenance_mut::<u8>(physical), len)
    };
}

#[cfg(target_arch = "aarch64")]
global_asm!(r#"
    .text
    .balign 4
    .globl limen_uefi_user_start
limen_uefi_user_start:
    cmp x1,#1
    b.ne .Lfirst
    ldr x9,[x0]
    ldr x10,.Luefi_start_magic
    cmp x9,x10
    b.ne .Luefi_bad
    ldr x9,[x0,#80]
    str x9,[sp,#-16]!
    ldr x9,[sp],#16
    ldr x10,.Lmessage
    cmp x9,x10
    b.ne .Luefi_bad
    mov x3,#0x7874
    b .Luefi_exit
.Lfirst:
    cmp x1, #2
    b.ne .Luefi_bad
    ldp x19, x9, [x0]
    cmp x9, #160
    b.ne .Luefi_bad
    ldr x9, [x19]
    ldr x10, .Luefi_start_magic
    cmp x9, x10
    b.ne .Luefi_bad
    ldr x9, [x19, #8]
    cmp x9, #2
    b.ne .Luefi_bad
    ldr x9, [x19, #32]
    cmp x9, #{clock}
    b.ne .Luefi_bad
    ldr x22, [x19, #80]
    ldp x20, x21, [x19, #128]
    ldp x9, x10, [x19, #144]
    ldr x11, .Luefi_manifest
    cmp x9, x11
    b.ne .Luefi_bad
    cmp x10, #32
    b.ne .Luefi_bad
    ldp x9, x10, [x9]
    ldr x11, .Luefi_manifest_magic
    cmp x9, x11
    b.ne .Luefi_bad
    ldr x11, .Luefi_manifest_version
    cmp x10, x11
    b.ne .Luefi_bad
    ldr x8, .Luefi_recall
    mov x0, x21
    mov x1, #0
    mov x2, #2
    mov x3, x20
    mov x4, #7
    mov x5, #0
    svc #0
    cbnz x0, .Luefi_bad
    ldp x9, x10, [x19, #112]
    cmp x1, x9
    b.ne .Luefi_bad
    cmp x2, x10
    b.ne .Luefi_bad
    ldr x8, .Luefi_request
    mov x0, x20
    mov x1, #1
    mov x2, #4
    mov x3, x22
    mov x4, #0
    mov x5, #0
    svc #0
    cmp x0, #0x40000
    b.ne .Luefi_bad
    ldr x8, .Luefi_recall
    mov x0, x21
    mov x1, #1
    mov x2, #0
    mov x3, #0
    mov x4, #0
    mov x5, #0
    svc #0
    cmp x0, #0x40000
    b.ne .Luefi_bad
    ldr x8, .Luefi_forget
    mov x0, x21
    mov x1, #1
    mov x2, #0
    svc #0
    cmp x0, #0x60000
    b.ne .Luefi_bad
    mov x3, #{result}
    b .Luefi_exit
.Luefi_bad:
    mov x3, #0
.Luefi_exit:
    ldr x8, .Luefi_request
    mov x0, #0
    mov x1, #0
    mov x2, #2
    mov x4, #0
    mov x5, #0
    svc #0
    udf #0
    .balign 8
.Lmessage: .quad {message}
.Luefi_request: .quad {request}
.Luefi_recall: .quad {recall}
.Luefi_forget: .quad {forget}
.Luefi_start_magic: .quad {start_magic}
.Luefi_manifest: .quad {manifest}
.Luefi_manifest_magic: .quad {manifest_magic}
.Luefi_manifest_version: .quad 0x2000200002
    .globl limen_uefi_user_end
limen_uefi_user_end:
"#,
    request = const limen_treaty::control::REQUEST,
    recall = const limen_treaty::control::RECALL,
    forget = const limen_treaty::control::FORGET,
    message=const u64::from_le_bytes(*b"success!"),
    start_magic = const u64::from_le_bytes(*b"SHYRSTRT"),
    manifest_magic = const u64::from_le_bytes(*b"SHYRMNF\0"),
    manifest = const MANIFEST, clock = const CLOCK_DOMAIN, result = const USER_RETURN,
);

#[cfg(target_arch = "x86_64")]
global_asm!(r#"
    .text
    .globl limen_uefi_user_start
limen_uefi_user_start:
    cmp rsi, 1
    jne .Lfirst
    movabs r11, {start_magic}
    cmp [rdi],r11
    jne .Luefi_bad
    mov r11,[rdi + 80]
    push r11
    pop r11
    movabs r10,{message}
    cmp r11,r10
    jne .Luefi_bad
    mov r10d,0x7874
    jmp .Luefi_exit
.Lfirst:
    cmp rsi, 2
    jne .Luefi_bad
    mov rbx, [rdi]
    cmp qword ptr [rdi + 8], 160
    jne .Luefi_bad
    movabs r11, {start_magic}
    cmp [rbx], r11
    jne .Luefi_bad
    cmp qword ptr [rbx + 8], 2
    jne .Luefi_bad
    cmp qword ptr [rbx + 32], {clock}
    jne .Luefi_bad
    mov r12, [rbx + 128]
    mov r13, [rbx + 136]
    mov r14, [rbx + 80]
    mov r11, [rbx + 144]
    movabs r10, {manifest}
    cmp r11, r10
    jne .Luefi_bad
    cmp qword ptr [rbx + 152], 32
    jne .Luefi_bad
    movabs r10, {manifest_magic}
    cmp [r11], r10
    jne .Luefi_bad
    movabs r10, 0x2000200002
    cmp [r11 + 8], r10
    jne .Luefi_bad
    movabs rax, {recall}
    mov rdi, r13
    xor esi, esi
    mov edx, 2
    mov r10, r12
    mov r8d, 7
    xor r9d, r9d
    syscall
    test rax, rax
    jnz .Luefi_bad
    cmp rdx, [rbx + 112]
    jne .Luefi_bad
    cmp r8, [rbx + 120]
    jne .Luefi_bad
    movabs rax, {request}
    mov rdi, r12
    mov esi, 1
    mov edx, 4
    mov r10, r14
    xor r8d, r8d
    xor r9d, r9d
    syscall
    cmp rax, 0x40000
    jne .Luefi_bad
    movabs rax, {recall}
    mov rdi, r13
    mov esi, 1
    xor edx, edx
    xor r10d, r10d
    xor r8d, r8d
    xor r9d, r9d
    syscall
    cmp rax, 0x40000
    jne .Luefi_bad
    movabs rax, {forget}
    mov rdi, r13
    mov esi, 1
    xor edx, edx
    syscall
    cmp rax, 0x60000
    jne .Luefi_bad
    mov r10d, {result}
    jmp .Luefi_exit
.Luefi_bad:
    xor r10d, r10d
.Luefi_exit:
    movabs rax, {request}
    xor edi, edi
    xor esi, esi
    mov edx, 2
    xor r8d, r8d
    xor r9d, r9d
    syscall
    ud2
    .globl limen_uefi_user_end
limen_uefi_user_end:
"#,
    request = const limen_treaty::control::REQUEST,
    recall = const limen_treaty::control::RECALL,
    forget = const limen_treaty::control::FORGET,
    message=const u64::from_le_bytes(*b"success!"),
    start_magic = const u64::from_le_bytes(*b"SHYRSTRT"),
    manifest_magic = const u64::from_le_bytes(*b"SHYRMNF\0"),
    manifest = const MANIFEST, clock = const CLOCK_DOMAIN, result = const USER_RETURN,
);
