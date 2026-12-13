#![no_std]
#![no_main]

use core::{
    arch::{asm, global_asm},
    mem::offset_of,
    panic::PanicInfo,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
};
use metal::processor::execution::NativeSwitch;
use metal::processor::{
    LocalProtection, Protection,
    entry::riscv64::{Entry as EntryRegisters, MajorArrival, Observation, TerminalSet},
    execution::riscv64::{Callbacks, ExecutionSet, Frame, UserFrame},
};
use metal_platform::qemu::riscv64::{
    DTB_WINDOW_END, IMAGE_LOAD, SupervisorExecution, SupervisorTerminal, rv64_sbi_entry,
};
use metal_riscv64::processor::{
    Native,
    execution::{Frame as NativeFrame, Saved},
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

const STACK_BYTES: usize = 16 * 1024;

#[repr(C, align(16))]
struct Stack {
    bytes: [u8; STACK_BYTES],
}

impl Stack {
    const EMPTY: Self = Self {
        bytes: [0; STACK_BYTES],
    };
}

static mut EMERGENCY: Stack = Stack::EMPTY;
static EMERGENCY_TOP: AtomicPtr<u8> =
    AtomicPtr::new((&raw mut EMERGENCY).cast::<u8>().wrapping_add(STACK_BYTES));

#[unsafe(no_mangle)]
static LIMEN_RISCV_TERMINAL: TerminalSet =
    TerminalSet::new::<SupervisorTerminal>(&EMERGENCY_TOP, terminal_report);

static mut PEER_STACK: Stack = Stack::EMPTY;

#[repr(C)]
struct InterruptStack {
    stack: Stack,
    resident: &'static Resident,
}

const _: () = assert!(offset_of!(InterruptStack, resident) == STACK_BYTES);

static mut INTERRUPT_STACK: InterruptStack = InterruptStack {
    stack: Stack::EMPTY,
    resident: &PROCESSOR_RESIDENT,
};

#[unsafe(no_mangle)]
static LIMEN_RISCV_EXECUTION: ExecutionSet = ExecutionSet::new::<SupervisorExecution>(Callbacks {
    dispatch: interrupt,
    capture_user: reject_user,
    panic_stack: no_panic_stack,
    suspend: unexpected_suspend,
});

global_asm!(
    r#"
    .section .bss.limen_major_stack,"aw",@nobits
    .balign 16
    .space {bytes}
"#,
    bytes = const STACK_BYTES,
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

struct SwitchWitness {
    original: Saved,
    peer: Saved,
    entered: bool,
}

extern "C" fn peer(argument: *const ()) -> ! {
    let witness = argument.cast_mut().cast::<SwitchWitness>();
    let base = (&raw const PEER_STACK).addr();
    assert!((base..base + STACK_BYTES).contains(&local::stack_pointer()));
    assert_eq!(local::address(), resident_address());
    unsafe {
        (&raw mut (*witness).entered).write(true);
        Saved::switch(
            &raw mut (*witness).peer,
            &raw const (*witness).original,
            argument,
        );
    }
    panic!("unexpected return to independent peer");
}

fn check_switch() {
    let top = (&raw const PEER_STACK).addr() + STACK_BYTES;
    let mut witness = SwitchWitness {
        original: Saved::EMPTY,
        peer: Saved::from_entry(top, peer),
        entered: false,
    };
    unsafe {
        Saved::switch(
            &raw mut witness.original,
            &raw const witness.peer,
            (&raw mut witness).cast(),
        );
    }
    let ordinary = (&raw const _major_stack_start).addr()..(&raw const _major_stack_end).addr();
    assert!(ordinary.contains(&local::stack_pointer()));
    assert!(witness.entered);
    write("PASS processor-metal-guest native RV64 switch restored the original frame\n");
}

extern "C" fn interrupt(frame: &mut Frame, cause: usize) -> bool {
    // This image fixed SupervisorExecution as its sole capture provider.
    let frame = unsafe { &*core::ptr::from_ref(frame).cast::<NativeFrame>() };
    let base = (&raw const INTERRUPT_STACK).addr();
    let ordinary = (&raw const _major_stack_start).addr()..(&raw const _major_stack_end).addr();
    assert_eq!(cause, (1 << (usize::BITS - 1)) | 1);
    assert_eq!(local::address(), resident_address());
    assert_eq!(frame.registers[4], resident_address());
    assert_eq!(frame.extension, 0);
    assert!(ordinary.contains(&frame.registers[2]));
    assert!((base..base + STACK_BYTES).contains(&local::stack_pointer()));
    unsafe { asm!("csrci sip, 2", options(nostack)) };
    PROCESSOR_RESIDENT
        .interrupts
        .fetch_add(1, Ordering::Release);
    true
}

extern "C" fn reject_user(_: &UserFrame, _: usize) -> *const UserFrame {
    core::ptr::null()
}

extern "C" fn no_panic_stack() -> usize {
    0
}

extern "C" fn unexpected_suspend(_: *mut ()) {
    panic!("independent image admitted no extension window");
}

unsafe extern "C" fn processor_test_main(hart: usize, dtb: usize, stack: usize) -> ! {
    assert_eq!(hart, 0);
    assert!((IMAGE_LOAD..DTB_WINDOW_END).contains(&resident_address()));
    assert!((IMAGE_LOAD..DTB_WINDOW_END).contains(&dtb));
    assert_eq!(stack, (&raw const _major_stack_end).addr());
    assert!(protect().is_none());
    unsafe { local::install(resident_address()) };
    check_switch();
    unsafe {
        (LIMEN_RISCV_EXECUTION.install)(EntryRegisters {
            vector: LIMEN_RISCV_EXECUTION.vector as *const () as usize,
            scratch: (&raw const INTERRUPT_STACK.resident).addr(),
        })
    };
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
            write("PASS processor-metal-guest native IRQ capture restored the interrupted frame\n");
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
    assert!((emergency..emergency + STACK_BYTES).contains(&local::stack_pointer()));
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

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    write("FAIL processor-metal-guest assertion\n");
    outcome::finish(false)
}
