#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use core::{
    arch::{asm, naked_asm, x86_64::__cpuid},
    sync::atomic::{AtomicUsize, Ordering},
};
use guest::platform;
use limen_server::{
    entry::hook::Binding,
    metal::processor::treaty::{Interrupt, RuntimeTrap},
};

const VECTOR: u8 = 0xf2;
static CAPTURED: AtomicUsize = AtomicUsize::new(0);
static HOOK: Binding<()> = Binding::new((), catch);
static TRAP: RuntimeTrap = RuntimeTrap::new(VECTOR, HOOK.entry());
static PATTERN: [u8; 32] = [
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b, 0x0c, 0x0d, 0x0e, 0x0f,
    0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x1b, 0x1c, 0x1d, 0x1e, 0x1f,
];
static SCRATCH: [u8; 32] = [0xfb; 32];

guest::entry! {
    platform: platform::Platform {
        vector: platform::Vector::Avx,
        ..platform::Platform::native(1)
    },
    test: |_boot| {
        check();
        guest::finish()
    },
}

fn check() {
    assert!(__cpuid(0).eax >= 0x0d);
    assert_eq!(
        __cpuid(1).ecx & ((1 << 26) | (1 << 28)),
        (1 << 26) | (1 << 28)
    );
    // The image owns the original controls before installing a runtime.
    let cr4: usize;
    unsafe {
        asm!("mov {}, cr4", out(reg) cr4, options(nostack));
        asm!("mov cr4, {}", in(reg) cr4 | (1 << 18), options(nostack));
        asm!("xsetbv", in("eax") 7u32, in("edx") 0u32, in("ecx") 0u32, options(nostack));
        TRAP.install().unwrap();
    }
    let mut actual = [0; 32];
    unsafe { interrupted(PATTERN.as_ptr(), actual.as_mut_ptr()) };
    assert_eq!(CAPTURED.load(Ordering::Relaxed), 1);
    assert_eq!(actual, PATTERN);
    limen_server::metal::platform::boot::treaty::write(
        "PASS x86-xstate original-ymm=1 isolated-irq=1 restore=1\n",
    );
}

fn catch(_: &(), interrupt: Interrupt<'_>) {
    assert_eq!(interrupt.vector(), VECTOR);
    let mut before = [0; 32];
    unsafe { overwrite(before.as_mut_ptr(), SCRATCH.as_ptr()) };
    assert_eq!(before[16..], [0; 16]);
    CAPTURED.fetch_add(1, Ordering::Relaxed);
}

#[unsafe(naked)]
unsafe extern "win64" fn interrupted(_original: *const u8, _returned: *mut u8) {
    naked_asm!(
        "vmovdqu ymm0, [rcx]",
        "int {vector}",
        "vmovdqu [rdx], ymm0",
        "vzeroupper",
        "ret",
        vector = const VECTOR,
    );
}

#[unsafe(naked)]
unsafe extern "win64" fn overwrite(_previous: *mut u8, _scratch: *const u8) {
    naked_asm!("vmovdqu [rcx], ymm0", "vmovdqu ymm0, [rdx]", "ret");
}
