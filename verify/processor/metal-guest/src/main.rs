#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    mem::offset_of,
    panic::PanicInfo,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
};
use metal::processor::{
    LocalProtection, Protection,
    entry::riscv64::{MajorArrival, Observation, TerminalSet},
};
use metal_platform::riscv64::{DTB_WINDOW_END, IMAGE_LOAD, SupervisorTerminal, rv64_sbi_entry};
use metal_riscv64::processor::{
    Native,
    local::{self, NativePrefix},
};

use guest_support as outcome;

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

rv64_sbi_entry!();

#[unsafe(no_mangle)]
static LIMEN_RISCV_MAJOR: MajorArrival = processor_test_main;

const EMERGENCY_BYTES: usize = 16 * 1024;
#[repr(C, align(16))]
struct EmergencyStack {
    bytes: [u8; EMERGENCY_BYTES],
}
static mut EMERGENCY: EmergencyStack = EmergencyStack {
    bytes: [0; EMERGENCY_BYTES],
};
static EMERGENCY_TOP: AtomicPtr<u8> = AtomicPtr::new(
    (&raw mut EMERGENCY)
        .cast::<u8>()
        .wrapping_add(EMERGENCY_BYTES),
);

#[unsafe(no_mangle)]
static LIMEN_RISCV_TERMINAL: TerminalSet =
    TerminalSet::new::<SupervisorTerminal>(&EMERGENCY_TOP, terminal_report);

global_asm!(
    r#"
    .section .bss.limen_major_stack,"aw",@nobits
    .balign 16
    .space 16384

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

fn protect() -> Option<Protection<'static>> {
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

unsafe extern "C" fn processor_test_main(hart: usize, dtb: usize, stack: usize) -> ! {
    assert_eq!(hart, 0);
    assert!((IMAGE_LOAD..DTB_WINDOW_END).contains(&resident_address()));
    assert!((IMAGE_LOAD..DTB_WINDOW_END).contains(&dtb));
    assert_eq!(stack, (&raw const _major_stack_end).addr());
    assert!(protect().is_none());
    unsafe {
        asm!(
            "lla t0, processor_test_trap", "csrw stvec, t0",
            out("t0") _, options(nostack),
        )
    };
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
            unsafe {
                asm!(
                    "csrci sstatus, 2", "csrw stvec, {vector}", "unimp",
                    vector = in(reg) LIMEN_RISCV_TERMINAL.entry().vector,
                    options(noreturn),
                )
            };
        }
        core::hint::spin_loop();
    }
    panic!("expected a supervisor software interrupt");
}

fn terminal_report(observation: Observation, panic_sp: Option<usize>) -> ! {
    let ordinary = (&raw const _major_stack_start).addr()..(&raw const _major_stack_end).addr();
    let emergency = (&raw const EMERGENCY).addr();
    assert!(ordinary.contains(&observation.stack));
    assert!((emergency..emergency + EMERGENCY_BYTES).contains(&local::stack_pointer()));
    assert_eq!(observation.cause, 2);
    assert!(panic_sp.is_none());
    assert!(EMERGENCY_TOP.load(Ordering::Acquire).is_null());
    write("PASS processor-metal-guest native terminal claimed the Image's stack\n");
    outcome::finish(true)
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
