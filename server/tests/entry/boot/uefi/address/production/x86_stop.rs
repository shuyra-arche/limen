//! Independent q35 witness for the departed AP's non-returning HLT loop.

use core::{
    arch::{asm, global_asm},
    mem::MaybeUninit,
    ptr,
    sync::atomic::{
        AtomicBool, AtomicU64, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use metal::model::PhysicalRange;

static APIC: AtomicUsize = AtomicUsize::new(0);
static ARMED: AtomicBool = AtomicBool::new(false);
static OBSERVED: AtomicBool = AtomicBool::new(false);
static PROBE: AtomicU64 = AtomicU64::new(0);

#[repr(align(16))]
struct Idt([u128; 256]);
static mut IDT: MaybeUninit<Idt> = MaybeUninit::uninit();

#[repr(C, packed)]
struct Descriptor {
    limit: u16,
    base: usize,
}

pub(super) fn prepare(registers: PhysicalRange) {
    assert_eq!(registers.length().get(), 4096);
    assert_eq!(APIC.swap(registers.start().get() as usize, Release), 0);
}

pub(super) fn apic() -> usize {
    APIC.load(Acquire)
}

pub(super) fn park() -> ! {
    let original = uefi_fixture::q35::Idtr::read();
    assert_eq!(original.limit as usize, size_of::<Idt>() - 1);
    let code: u16;
    unsafe { asm!("mov {:x}, cs", out(reg) code, options(nomem, nostack, preserves_flags)) };
    let address = limen_uefi_park_nmi as *const () as usize as u128;
    let gate =
        (address & 0xffff) | (u128::from(code) << 16) | (0x8eu128 << 40) | ((address >> 16) << 48);
    let idt = (&raw mut IDT).cast::<Idt>();
    unsafe {
        // IDTR requires no alignment for the original packed gate array.
        ptr::copy_nonoverlapping(
            ptr::with_exposed_provenance::<u8>(original.base),
            idt.cast::<u8>(),
            size_of::<Idt>(),
        );
        (&mut (*idt).0)[2] = gate;
        let descriptor = Descriptor {
            limit: original.limit,
            base: idt.addr(),
        };
        asm!("cli", "lidt [{}]", in(reg) &descriptor, options(nostack));
        limen_uefi_park()
    }
}

pub(super) fn observed(target: usize) -> bool {
    if OBSERVED.load(Acquire) {
        return true;
    }
    if !ARMED.load(Acquire) {
        return false;
    }
    let now = uefi_fixture::q35::tsc();
    if now.wrapping_sub(PROBE.load(Relaxed)) < uefi_fixture::q35::tsc_frequency() / 1000 {
        return false;
    }
    // AP startup finished before Seal, and its ICR owner has left. The
    // survivor is the sole controller writer for this q35 fixture now.
    // The original startup controller still owns its UC identity
    // window. The post-Seal witness uses the actual supervisor Device VA.
    let address = super::runtime::plan().devices().unwrap().start() as usize;
    assert_ne!(address, apic());
    let low = ptr::with_exposed_provenance_mut::<u32>(address + 0x300);
    let high = ptr::with_exposed_provenance_mut::<u32>(address + 0x310);
    let target = u32::from(u8::try_from(target).unwrap());
    unsafe {
        if low.read_volatile() & (1 << 12) != 0 {
            return false;
        }
        PROBE.store(now, Relaxed);
        high.write_volatile(target << 24);
        low.write_volatile(4 << 8); // Physical destination, NMI delivery.
    }
    false
}

unsafe extern "sysv64" {
    fn limen_uefi_park() -> !;
    fn limen_uefi_park_nmi() -> !;
}

global_asm!(
    ".text",
    ".globl limen_uefi_park",
    "limen_uefi_park:",
    "cli",
    "mov byte ptr [rip + {armed}], 1",
    "2: hlt",
    ".Lpark_resume: jmp 2b",
    ".globl limen_uefi_park_nmi",
    "limen_uefi_park_nmi:",
    "push rax",
    "lea rax, [rip + .Lpark_resume]",
    // The NMI is accepted as evidence only after the actual HLT. An
    // early NMI returns to the original parked path without a receipt.
    "cmp [rsp + 8], rax",
    "jne 3f",
    "test qword ptr [rsp + 24], 0x200",
    "jnz 3f",
    "mov byte ptr [rip + {observed}], 1",
    "3: pop rax",
    "iretq",
    armed = sym ARMED,
    observed = sym OBSERVED,
);
