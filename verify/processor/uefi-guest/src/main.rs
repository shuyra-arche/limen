#![no_std]
#![no_main]

use core::{arch::asm, fmt::Write, panic::PanicInfo};
#[cfg(target_arch = "x86_64")]
use limen_server::metal::platform::firmware::uefi::AcpiInput;
#[cfg(target_arch = "aarch64")]
use {metal::description::treaty::devicetree::DeviceTree, limen_server::metal::platform::firmware::uefi::DeviceTree as LoaderTree};
use limen_server::{
    entry::boot::{Boot, Occupant},
    metal::{
        platform::{
            boot::treaty::{self as diagnostic, MajorMaterial},
            firmware::uefi::Loader,
        },
        processor::treaty::{ProcessorLocalStorage, Stack, Terminal},
        sync::treaty::{Supply, turn_capacity},
    },
};
use metal::model::{PhysicalAddress, PhysicalRange};
use metal_platform::uefi::{self as platform, FinalMap, ProcessorMasking};
use uefi::Status;

limen_server::limen_processor_registers!(platform::ProcessorRegisters);
#[cfg(target_arch = "aarch64")]
limen_server::limen_arm_startup!(platform::El1Startup);
#[cfg(target_arch = "aarch64")]
limen_server::limen_arm_terminal!(platform::El1Terminal);
#[cfg(target_arch = "aarch64")]
limen_server::limen_arm_execution!(platform::El1Execution);
#[cfg(target_arch = "x86_64")]
limen_server::limen_x86_startup!(platform::LongModeStartup);
#[cfg(target_arch = "x86_64")]
limen_server::limen_x86_terminal!(platform::LongModeTerminal);
#[cfg(target_arch = "x86_64")]
limen_server::limen_x86_execution!(platform::LongModeExecution);
limen_server::limen_mmu_maintenance!(platform::MmuRegisters);
#[cfg(target_arch = "x86_64")]
limen_server::limen_mmu_root!(platform::MmuRegisters);
#[cfg(target_arch = "x86_64")]
limen_server::limen_x86_translation!(platform::MmuRegisters);
#[cfg(target_arch = "x86_64")]
limen_server::limen_xapic_registers!(platform::XapicRegisters);
#[cfg(target_arch = "aarch64")]
metal::limen_cache_publication!(platform::CacheMaintenance);
#[cfg(target_arch = "aarch64")]
metal::limen_device_barrier!(platform::DeviceBarrier);
#[cfg(target_arch = "aarch64")]
limen_server::limen_arm_translation!(platform::MmuRegisters);
#[cfg(target_arch = "aarch64")]
limen_server::limen_gic_cpu_registers!(platform::GicCpuRegisters);
#[cfg(target_arch = "aarch64")]
limen_server::limen_virtual_comparator!(platform::VirtualComparator);

#[path = "../../../../server/tests/metal/sync/native.rs"]
mod local;
use guest_support as outcome;

const NODES: usize = 5;
static STACK: Stack<{ 64 * 1024 }> = Stack::new();
static LOCAL: ProcessorLocalStorage<limen_server::metal::sync::treaty::Supply<NODES>, ProcessorMasking> =
    ProcessorLocalStorage::with_idle(Supply::new());
static MATERIAL: MajorMaterial = MajorMaterial::new(&STACK, &LOCAL);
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
    unsafe { diagnostic::major(platform::boot_processor(), &input, &TERMINAL, &MATERIAL) }
}

#[unsafe(no_mangle)]
extern "Rust" fn limen_platform_ready(mut boot: Boot<'_>) -> ! {
    assert_eq!(boot.processor(), unsafe { platform::boot_processor() });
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
