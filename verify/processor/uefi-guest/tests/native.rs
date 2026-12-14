#![no_std]
#![no_main]

use core::{arch::asm, fmt::Write, panic::PanicInfo};
#[cfg(target_arch = "x86_64")]
use metal::firmware::uefi::AcpiInput;
use metal::model::{PhysicalAddress, PhysicalRange};
#[cfg(target_arch = "aarch64")]
use metal::{
    description::treaty::devicetree::DeviceTree, firmware::uefi::DeviceTree as LoaderTree,
};
use metal_platform::{
    qemu::machine::{self, ProcessorMasking},
    uefi::{self as platform, FinalMap},
};
use uefi::Status;
use {
    limen_server::{
        entry::boot::{Boot, Occupant},
        utils::sync::treaty::{Supply, turn_capacity},
    },
    metal::{
        boot::treaty::{self as diagnostic, MajorMaterial},
        firmware::uefi::Loader,
        processor::treaty::{ProcessorLocalStorage, Stack, Terminal},
    },
};

metal::processor::assembly::limen_processor_registers!(machine::ProcessorRegisters);
#[cfg(target_arch = "aarch64")]
metal::processor::assembly::limen_arm_startup!(machine::El1Startup);
#[cfg(target_arch = "aarch64")]
metal::processor::assembly::limen_arm_terminal!(machine::El1Terminal);
#[cfg(target_arch = "aarch64")]
metal::processor::assembly::limen_arm_execution!(machine::El1Execution);
#[cfg(target_arch = "x86_64")]
metal::processor::assembly::limen_x86_startup!(machine::LongModeStartup);
#[cfg(target_arch = "x86_64")]
metal::processor::assembly::limen_x86_terminal!(machine::LongModeTerminal);
#[cfg(target_arch = "x86_64")]
metal::processor::assembly::limen_x86_execution!(machine::LongModeExecution);
#[cfg(target_arch = "x86_64")]
metal::memory::mmu::assembly::limen_x86_translation!(machine::MmuRegisters);
#[cfg(target_arch = "x86_64")]
metal::memory::access::assembly::limen_instruction_publication!(machine::ImagePublication);
#[cfg(target_arch = "x86_64")]
machine::limen_xapic_registers!(machine::XapicRegisters);
#[cfg(target_arch = "aarch64")]
metal::memory::access::assembly::limen_cache_publication!(machine::CacheMaintenance);
metal::memory::access::assembly::limen_device_barrier!(machine::DeviceBarrier);
#[cfg(target_arch = "aarch64")]
metal::memory::mmu::assembly::limen_arm_translation!(machine::MmuRegisters);
#[cfg(target_arch = "aarch64")]
machine::limen_gic_cpu_registers!(machine::GicCpuRegisters);
#[cfg(target_arch = "aarch64")]
machine::limen_virtual_comparator!(machine::VirtualComparator);

#[path = "../../../../server/tests/utils/sync/native.rs"]
mod local;
use guest_support as outcome;

guest_support::declare!(guest_support::platform::Platform::native(1));

const NODES: usize = 5;
static STACK: Stack<{ 64 * 1024 }> = Stack::new();
static LOCAL: ProcessorLocalStorage<
    limen_server::utils::sync::treaty::Supply<NODES>,
    ProcessorMasking,
> = ProcessorLocalStorage::with_idle(Supply::new());
static MATERIAL: MajorMaterial = MajorMaterial::new(&STACK, &LOCAL, receive);
static TERMINAL: Terminal = Terminal::new(Some(write_byte), Some(|passed| outcome::finish(passed)));

#[uefi::entry]
fn main() -> Status {
    let image = match platform::loaded_image() {
        Ok(extent) => PhysicalRange::new(
            PhysicalAddress::new(extent.start),
            PhysicalAddress::new(extent.end),
        )
        .expect("nonempty Platform image extent"),
        Err(status) => return status,
    };
    #[cfg(target_arch = "x86_64")]
    let Some(rsdp) = platform::acpi_root().map(PhysicalAddress::new) else {
        return Status::NOT_FOUND;
    };
    #[cfg(target_arch = "aarch64")]
    let tree = match unsafe {
        platform::copy_device_tree(|bytes| {
            DeviceTree::new(bytes)
                .map(|_| ())
                .map_err(|_| Status::COMPROMISED_DATA)
        })
    } {
        Ok(bytes) => Some(LoaderTree::Memory(bytes)),
        Err(status) => return status,
    };
    #[cfg(target_arch = "x86_64")]
    let tree = None;

    // The image stays in the original firmware identity mappings and keeps
    // the retained descriptors and descriptions live across the Server entry.
    let map = unsafe { FinalMap::exit_boot_services() };
    #[cfg(target_arch = "x86_64")]
    let read = |range: PhysicalRange| map.read_acpi(range.start().get()..range.end().get());
    #[cfg(target_arch = "x86_64")]
    let acpi = Some(AcpiInput { rsdp, read: &read });
    #[cfg(target_arch = "aarch64")]
    let acpi = None;
    let input = Loader {
        image,
        descriptors: map.descriptors(),
        stride: map.stride(),
        version: map.version(),
        descriptor_limit: 512,
        device_tree: tree,
        acpi,
    };
    unsafe { diagnostic::major(machine::boot_processor(), &input, &TERMINAL, &MATERIAL) }
}

fn receive(admission: diagnostic::Admission<'_>) -> ! {
    let mut boot = Boot::from_major(admission);
    assert_eq!(boot.processor(), unsafe { machine::boot_processor() });
    assert_eq!(boot.stack_range(), STACK.range());
    assert!(boot.take_major().is_some());
    assert!(boot.take_major().is_none());
    assert_eq!(turn_capacity(), Some(NODES));
    assert!(
        boot.firmware_map()
            .unwrap()
            .regions()
            .any(|region| region.kind == 7)
    );
    assert!(
        boot.exclusions()
            .entries()
            .any(|entry| entry.occupant == Occupant::FirmwareMap)
    );
    #[cfg(target_arch = "aarch64")]
    assert!(boot.conventional_ram().unwrap().next().is_some());
    #[cfg(target_arch = "x86_64")]
    assert!(boot.acpi().unwrap().madt().is_some());
    local::check();
    diagnostic::write(
        "PASS processor-uefi-guest production boot, firmware handoff and local Turn\n",
    );
    outcome::finish(true)
}

// These two channels are supplied by the QEMU verification machine.
fn write_byte(byte: u8) -> bool {
    #[cfg(target_arch = "aarch64")]
    unsafe {
        asm!("hlt #0xf000", inlateout("x0") 0x03_usize => _, in("x1") &byte, options(nostack));
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        asm!("out dx, al", in("dx") 0xe9_u16, in("al") byte, options(nostack));
    }
    true
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    if let Some(mut console) = diagnostic::console() {
        let _ = writeln!(console, "FAIL processor-uefi-guest: {info}");
    }
    outcome::finish(false)
}
