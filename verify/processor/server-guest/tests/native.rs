#![no_std]
#![no_main]

use core::{fmt::Write, panic::PanicInfo};
use metal_platform::qemu::riscv64::{
    DTB_WINDOW_END, IMAGE_LOAD, MmuRegisters, ProcessorMasking, ProcessorRegisters, SbiTransport,
    SupervisorExecution, SupervisorStartup, SupervisorTerminal, rv64_sbi_entry,
};
use {
    limen_server::{
        entry::boot::Boot,
        utils::sync::treaty::{Supply, turn_capacity},
    },
    metal::{
        boot::treaty as diagnostic,
        processor::treaty::{Minor, ProcessorLocalStorage, Stack, Startup},
    },
};

#[path = "../../../../server/tests/utils/sync/turn/native.rs"]
mod joint;
#[path = "../../../../server/tests/utils/sync/native.rs"]
mod local;
use guest_support as outcome;

guest_support::declare!(guest_support::platform::Platform::native(2));

const NODES: usize = 5;
const EXCESS: usize = NODES + 1;
const PREFIX: usize = NODES - 1;

rv64_sbi_entry!();
metal::processor::assembly::limen_riscv_execution!(SupervisorExecution);
metal::interrupt::assembly::limen_supervisor_interrupts!(
    metal_platform::qemu::riscv64::SupervisorRegisters
);
metal::memory::access::assembly::limen_device_barrier!(
    metal_platform::qemu::riscv64::DeviceBarrier
);
metal::memory::access::assembly::limen_instruction_publication!(
    metal_platform::qemu::riscv64::ImagePublication
);
metal::boot::assembly::limen_riscv_major!(
    stack: 64 * 1024,
    supply: limen_server::utils::sync::treaty::Supply<{NODES}>,
    protection: ProcessorMasking,
    firmware: SbiTransport,
    registers: ProcessorRegisters,
    mmu: MmuRegisters,
    startup: SupervisorStartup,
    terminal: SupervisorTerminal,
    receive: receive,
);
static MINOR_STACK: Stack<{ 64 * 1024 }> = Stack::new();
static MINOR_LOCAL: ProcessorLocalStorage<
    limen_server::utils::sync::treaty::Supply<NODES>,
    ProcessorMasking,
> = ProcessorLocalStorage::with_idle(Supply::new());
static MINOR: Minor = Minor::new(&MINOR_STACK, &MINOR_LOCAL);

fn receive(admission: diagnostic::Admission<'_>) -> ! {
    let mut boot = Boot::from_major(admission);
    let major = boot.processor();
    assert_ne!(major, usize::MAX);
    assert!(!boot.stack_range().is_empty());
    let dtb = boot.device_tree().expect("admitted Platform DTB");
    assert!((IMAGE_LOAD..DTB_WINDOW_END).contains(&dtb.start));
    assert!(dtb.end <= DTB_WINDOW_END);
    let _original_major = boot.take_major().expect("production Major");
    assert!(boot.take_major().is_none());
    assert_eq!(turn_capacity(), Some(NODES));

    local::check();
    local::check_enabled();
    diagnostic::write("PASS production Leaf / Turn / Snap and original SIE\n");

    let target = boot
        .riscv_cpus()
        .candidates()
        .filter(|cpu| cpu.enabled())
        .map(|cpu| usize::try_from(cpu.id()).unwrap())
        .find(|hart| *hart != major)
        .expect("one distinct firmware-admitted minor");
    let service = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .expect("SBI HSM");
    assert!(service.is_stopped(target).unwrap());
    let mut startup = Startup::Sbi(service);
    // The original image, stacks and descriptors remain under the Boot
    // firmware mapping for both harts until the emulator ends this guest.
    unsafe { MINOR.start(target, minor, major, &mut startup) }
        .expect("start minor via production Server");
    joint::major::<NODES, EXCESS>();
    assert!(MINOR.ready());
    diagnostic::write(
        "PASS production MCS Busy-prefix retirement, handoff and 256 joint updates\n",
    );
    diagnostic::write("PASS processor-server-guest\n");
    outcome::finish(true)
}

fn minor(processor: usize, major: usize) -> ! {
    assert_ne!(processor, major);
    assert!(MINOR.ready());
    joint::minor::<NODES, EXCESS, PREFIX>();
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    if let Some(mut console) = diagnostic::console() {
        let _ = writeln!(console, "FAIL processor-server-guest: {info}");
    }
    outcome::finish(false)
}
