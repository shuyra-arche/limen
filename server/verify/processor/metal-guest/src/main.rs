#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    mem::offset_of,
    panic::PanicInfo,
    sync::atomic::{AtomicUsize, Ordering},
};
use metal::processor::{LocalProtection, Protection};
use metal_platform::riscv64::{DTB_WINDOW_END, IMAGE_LOAD};
use metal_riscv64::processor::{
    Native,
    local::{self, NativePrefix},
};

#[path = "../../../guest/outcome/mod.rs"]
mod outcome;

#[repr(C)]
struct Resident {
    prefix: NativePrefix,
    interrupts: AtomicUsize,
    protection: LocalProtection<Native>,
}

// The fixture starts and accesses this resident storage on one hart. Its trap
// uses only the atomic receipt, never the ordinary Rust protection state.
unsafe impl Sync for Resident {}

#[unsafe(no_mangle)]
static PROCESSOR_RESIDENT: Resident = Resident {
    prefix: NativePrefix::new(),
    interrupts: AtomicUsize::new(0),
    protection: LocalProtection::new(),
};

const _: () = assert!(offset_of!(Resident, prefix) == 0);
const _: () = assert!(NativePrefix::EXTENSION_WINDOW == 0);

global_asm!(
    r#"
    .section .bss.limen_major_stack,"aw",@nobits
    .balign 16
    .space 16384

    .section .text._start
    .global _start
_start:
    .option push
    .option norelax
    la gp, __global_pointer$
    .option pop
    la sp, _major_stack_end
    csrci sstatus, 2
    csrw sie, zero
    csrw sscratch, zero
    mv tp, zero
    la t0, processor_test_trap
    csrw stvec, t0
    tail processor_test_main

    .section .text
    .balign 4
processor_test_trap:
    addi sp, sp, -16
    sd t0, 0(sp)
    sd t1, 8(sp)
    csrr t0, scause
    li t1, 0x8000000000000001
    bne t0, t1, .Lunexpected
    la t0, PROCESSOR_RESIDENT
    bne tp, t0, .Lunexpected
    ld t1, {extension}(tp)
    bnez t1, .Lunexpected
    csrci sip, 2
    addi t1, tp, {interrupts}
    li t0, 1
    amoadd.d.rl zero, t0, (t1)
    ld t0, 0(sp)
    ld t1, 8(sp)
    addi sp, sp, 16
    sret
.Lunexpected:
    tail processor_test_unexpected
"#,
    extension = const NativePrefix::EXTENSION_WINDOW,
    interrupts = const offset_of!(Resident, interrupts),
);

unsafe extern "C" {
    static _major_stack_start: u8;
    static _major_stack_end: u8;
}

fn resident_address() -> usize {
    (&raw const PROCESSOR_RESIDENT).expose_provenance()
}

fn protect() -> Option<Protection<'static, Native>> {
    if local::address() != resident_address() {
        return None;
    }
    let start = (&raw const _major_stack_start).addr();
    let end = (&raw const _major_stack_end).addr();
    (start..end).contains(&local::stack_pointer()).then(|| {
        // This fixture controls stvec and is on its verified ordinary stack
        // with its own installed prefix. IRQ handlers cannot acquire this state.
        unsafe { PROCESSOR_RESIDENT.protection.acquire() }
    })
}

fn enabled() -> bool {
    let status: usize;
    unsafe { asm!("csrr {}, sstatus", out(reg) status, options(nostack)) };
    status & 2 != 0
}

fn received() -> usize {
    PROCESSOR_RESIDENT.interrupts.load(Ordering::Acquire)
}

#[unsafe(no_mangle)]
extern "C" fn processor_test_main(hart: usize) -> ! {
    assert_eq!(hart, 0);
    assert!((IMAGE_LOAD..DTB_WINDOW_END).contains(&resident_address()));
    assert!(protect().is_none());
    unsafe { local::install(resident_address()) };
    assert!(!enabled());

    let outer = protect().unwrap();
    let nested = protect().unwrap();
    drop(outer);
    assert!(!enabled());
    drop(nested);
    assert!(!enabled());

    unsafe { asm!("csrsi sie, 2", "csrsi sstatus, 2", options(nostack)) };
    assert!(enabled());
    let outer = protect().unwrap();
    let nested = protect().unwrap();
    unsafe { asm!("csrsi sip, 2", options(nostack)) };
    assert_eq!(received(), 0);
    drop(nested);
    assert!(!enabled());
    assert_eq!(received(), 0);
    drop(outer);
    for _ in 0..4096 {
        if received() == 1 {
            assert!(enabled());
            write("PASS processor-metal-guest original mask restored; received=1\n");
            outcome::finish(true);
        }
        core::hint::spin_loop();
    }
    panic!("expected a supervisor software interrupt");
}

fn write(text: &str) {
    let uart = 0x1000_0000 as *mut u8;
    for byte in text.bytes() {
        unsafe {
            while uart.add(5).read_volatile() & 0x20 == 0 {
                core::hint::spin_loop();
            }
            uart.write_volatile(byte);
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn processor_test_unexpected() -> ! {
    write("FAIL processor-metal-guest unexpected trap\n");
    outcome::finish(false)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    write("FAIL processor-metal-guest assertion\n");
    outcome::finish(false)
}
