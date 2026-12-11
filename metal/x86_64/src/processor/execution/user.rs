//! Native CPL3 entry and scoped SYSCALL capture on the original User stack.

use core::{
    arch::{asm, naked_asm, x86_64::__cpuid},
    mem::offset_of,
};
use metal::processor::{
    entry::x86_64::TerminalSet,
    execution::x86_64::{USER_CALL, UserFrame, UserSelectors},
};

use crate::processor::terminal::LIMEN_X86_TERMINAL;

const FAULT_STRIDE: usize = 40;
const FS_BASE: u32 = 0xc000_0100;
const GS_BASE: u32 = 0xc000_0101;
const KERNEL_GS_BASE: u32 = 0xc000_0102;
const EFER: u32 = 0xc000_0080;
const STAR: u32 = 0xc000_0081;
const LSTAR: u32 = 0xc000_0082;
const FMASK: u32 = 0xc000_0084;

fn read_msr(index: u32) -> u64 {
    let low: u32;
    let high: u32;
    unsafe {
        asm!("rdmsr", in("ecx") index, out("eax") low, out("edx") high, options(nomem, nostack))
    };
    (u64::from(high) << 32) | u64::from(low)
}

unsafe fn write_msr(index: u32, value: u64) {
    unsafe {
        asm!("wrmsr", in("ecx") index, in("eax") value as u32, in("edx") (value >> 32) as u32, options(nostack))
    };
}

pub(super) unsafe fn controls_valid() -> bool {
    let control: u64;
    unsafe { asm!("mov {}, cr4", out(reg) control, options(nomem, nostack)) };
    // The caller supplies the exclusive controls. No inherited SYSCALL or
    // SYSENTER gate may be reachable, and EL0 cannot alter the base MSRs.
    const USER_CONTROLS: u64 = (1 << 16) | (1 << 22) | (1 << 24);
    let sysenter = __cpuid(1).edx & (1 << 11) != 0;
    let syscall =
        __cpuid(0x8000_0000).eax >= 0x8000_0001 && __cpuid(0x8000_0001).edx & (1 << 11) != 0;
    syscall
        && control & USER_CONTROLS == 0
        && read_msr(EFER) & 1 == 0
        && (!sysenter || read_msr(0x174) as u16 == 0)
}

pub(super) unsafe fn step(frame: &mut UserFrame, anchor: usize, selectors: UserSelectors) {
    let changed = [STAR, LSTAR, FMASK, KERNEL_GS_BASE, EFER];
    let original = changed.map(read_msr);
    let selected = [
        u64::from(selectors.kernel_code) << 32,
        syscall_entry as *const () as usize as u64,
        // Block debug, direction, interrupts and all privileged flags
        // before the first instruction touches the trusted stack.
        0x77700,
        anchor as u64,
        original[4] | 1,
    ];
    unsafe {
        core::ptr::with_exposed_provenance_mut::<usize>(anchor + 16).write(anchor);
        for (index, value) in changed.into_iter().zip(selected) {
            write_msr(index, value);
        }
        enter(
            frame,
            anchor,
            u64::from(selectors.code),
            u64::from(selectors.data),
        );
        for (index, value) in changed.into_iter().zip(original).rev() {
            write_msr(index, value);
        }
    }
}

pub(super) fn fault_vector(vector: u8) -> usize {
    fault_vectors as *const () as usize + usize::from(vector) * FAULT_STRIDE
}

#[unsafe(naked)]
unsafe extern "sysv64" fn syscall_entry() -> ! {
    naked_asm!(
        // SYSCALL does not switch RSP. Only the exclusive kernel GS base
        // may point at the original User-stack receiver.
        "swapgs",
        "mov gs:[8], rsp",
        "mov rsp, gs:[16]",
        // Construct the same supervisor capture shape as the fault gates.
        "push 0", "push qword ptr gs:[8]", "push r11", "push 0", "push rcx",
        "push 0", "push {call}", "jmp {capture}",
        call = const USER_CALL,
        capture = sym capture,
    );
}

#[unsafe(naked)]
unsafe extern "sysv64" fn fault_vectors() -> ! {
    naked_asm!(
        ".set user_vector, 0",
        ".rept 32",
        "2:",
        ".if user_vector != 8 && user_vector != 10 && user_vector != 11 && user_vector != 12 && user_vector != 13 && user_vector != 14 && user_vector != 17 && user_vector != 21 && user_vector != 29 && user_vector != 30",
        "test byte ptr [rsp + 8], 3",
        "jz 3f",
        "push 0",
        ".else",
        "test byte ptr [rsp + 16], 3",
        "jz 3f",
        ".endif",
        "push user_vector",
        "jmp {capture}",
        "3: mov rax, [rip + {terminal} + {terminal_vectors}]",
        "lea rax, [rax + user_vector * {terminal_stride}]",
        "jmp rax",
        ".fill {stride} - (. - 2b), 1, 0x90",
        ".set user_vector, user_vector + 1",
        ".endr",
        capture = sym capture,
        terminal = sym LIMEN_X86_TERMINAL,
        terminal_vectors = const TerminalSet::VECTORS,
        terminal_stride = const TerminalSet::VECTOR_BYTES,
        stride = const FAULT_STRIDE,
    );
}

#[unsafe(naked)]
unsafe extern "sysv64" fn enter(_: *mut UserFrame, _: usize, _: u64, _: u64) {
    naked_asm!(
        "push rbx", "push rbp", "push r12", "push r13", "push r14", "push r15",
        "push rdi",
        "mov r12, rdi",
        "mov r14, rdx",
        "mov r15, rcx",
        "mov rax, cr0",
        "push rax",
        "or rax, 8",
        "mov cr0, rax",
        "mov ecx, {gs_base}",
        "rdmsr",
        "shl rdx, 32",
        "or rax, rdx",
        "push rax",
        "xor eax, eax",
        "xor edx, edx",
        "wrmsr",
        "mov ecx, {fs_base}",
        "rdmsr",
        "shl rdx, 32",
        "or rax, rdx",
        "push rax",
        "xor eax, eax",
        "xor edx, edx",
        "wrmsr",
        "xor eax, eax",
        "mov ax, ds",
        "mov dx, es",
        "shl rdx, 16",
        "or rax, rdx",
        "xor edx, edx",
        "mov dx, fs",
        "shl rdx, 32",
        "or rax, rdx",
        "xor edx, edx",
        "mov dx, gs",
        "shl rdx, 48",
        "or rax, rdx",
        "push rax",
        "xor eax, eax",
        "mov ax, ss",
        "push rax",
        // The original kernel stack is reachable only from the reserved
        // slot immediately above the hardware User IST frame.
        "mov [rsi], rsp",
        "push r15",
        "push qword ptr [r12 + {stack}]",
        "mov rax, [r12 + {flags}]",
        "and eax, 0xcd5",
        "or eax, 2",
        "push rax",
        "push r14",
        "push qword ptr [r12 + {pc}]",
        "mov rax, [r12 + 0]", "mov rdi, [r12 + 8]", "mov rsi, [r12 + 16]",
        "mov rdx, [r12 + 24]", "mov r10, [r12 + 32]", "mov r8, [r12 + 40]",
        "mov r9, [r12 + 48]", "mov rcx, [r12 + 56]", "mov rbx, [r12 + 64]",
        "mov rbp, [r12 + 72]", "mov r11, [r12 + 80]", "mov r13, [r12 + 96]",
        "mov r14, [r12 + 104]", "mov r15, [r12 + 112]", "mov r12, [r12 + 88]",
        "iretq",
        fs_base = const FS_BASE,
        gs_base = const GS_BASE,
        stack = const offset_of!(UserFrame, stack),
        pc = const offset_of!(UserFrame, pc),
        flags = const offset_of!(UserFrame, flags),
    );
}

#[unsafe(naked)]
unsafe extern "sysv64" fn capture() -> ! {
    naked_asm!(
        "push r15", "push r14", "push r13", "push r12", "push r11",
        "push rbp", "push rbx", "push rcx", "push r9", "push r8",
        "push r10", "push rdx", "push rsi", "push rdi", "push rax",
        "cld",
        "mov r12, [rsp + 176]",
        "mov rdi, [r12 + 40]",
        "mov rdx, [rsp + 160]", "mov [rdi + {stack}], rdx",
        "mov rdx, [rsp + 136]", "mov [rdi + {pc}], rdx",
        "mov rdx, [rsp + 152]", "mov [rdi + {flags}], rdx",
        "mov rdx, [rsp + 120]", "mov [rdi + {vector}], rdx",
        "mov rsi, rsp", "mov ecx, 15", "rep movsq",
        "mov rsp, r12",
        "pop rax", "mov ss, ax",
        "pop rax",
        "mov ds, ax", "shr rax, 16", "mov es, ax",
        "shr rax, 16", "mov fs, ax", "shr rax, 16", "mov gs, ax",
        "pop rax", "mov rdx, rax", "shr rdx, 32",
        "mov ecx, {fs_base}", "wrmsr",
        "pop rax", "mov rdx, rax", "shr rdx, 32",
        "mov ecx, {gs_base}", "wrmsr",
        "pop rax", "mov cr0, rax", "add rsp, 8",
        "pop r15", "pop r14", "pop r13", "pop r12", "pop rbp", "pop rbx",
        "ret",
        fs_base = const FS_BASE,
        gs_base = const GS_BASE,
        stack = const offset_of!(UserFrame, stack),
        pc = const offset_of!(UserFrame, pc),
        flags = const offset_of!(UserFrame, flags),
        vector = const offset_of!(UserFrame, vector),
    );
}
