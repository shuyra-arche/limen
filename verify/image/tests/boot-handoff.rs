#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use guest::{Boot, platform};
use limen_treaty::model::{PhysicalAddress, PhysicalRange};

#[cfg(target_arch = "riscv64")]
#[path = "../../../server/tests/entry/boot/sbi/mod.rs"]
mod native;

#[cfg(target_os = "uefi")]
#[path = "../../../server/benches/metal/machine/stack.rs"]
mod stack;

#[cfg(target_os = "uefi")]
static mut WATERMARK: Option<stack::Watermark> = None;

#[cfg(target_os = "uefi")]
fn measured_complete() -> ! {
    // The original major's normal completion owns this last observation.
    let watermark = unsafe { (&mut *(&raw mut WATERMARK)).take().unwrap() };
    watermark.report("boot-handoff");
    guest::finish()
}
#[cfg(target_os = "uefi")]
#[path = "../../../server/tests/entry/boot/uefi/mod.rs"]
mod native;

fn check_resident<T>(boot: &Boot<'_>, description: &T) {
    let start = core::ptr::from_ref(description).addr();
    let end = start.checked_add(size_of::<T>()).unwrap();
    let physical = PhysicalRange::new(
        PhysicalAddress::new(start as u64),
        PhysicalAddress::new(end as u64),
    )
    .unwrap();
    let original = boot.stack_range();
    assert!(boot.image().covers(physical));
    assert!(end <= original.start || original.end <= start);
}

guest::entry! {
    platform: platform::Platform::native(4),
    prepare: native::prepare,
    // UEFI guests also publish and retire independent processor Decks.
    // Recoverable publication joins 18 nodes. A shared Candidate needs
    // nine resource owners, four receiver/Node pairs and the shared
    // Recovery Origin and Edge Pool (19). Ordinary Copy joins five resource
    // Turns and four authority paths (depth-four Flat, shallow Flat and two
    // Cell roots), with independent Flat and Cell Edge Pools: 22 total.
    // Retain both original stack bounds and the non-UEFI local supply.
    major: (
        if cfg!(target_os = "uefi") { 128 * 1024 } else { 32 * 1024 },
        if cfg!(target_os = "uefi") { 22 } else { 5 }
    ),
    test: |boot| {
        #[cfg(any(target_arch = "riscv64", target_arch = "aarch64"))]
        check_resident(&boot, boot.dtb_memory().expect("retained DTB memory"));
        #[cfg(target_arch = "riscv64")]
        check_resident(&boot, boot.riscv_cpus());
        #[cfg(target_arch = "x86_64")]
        check_resident(&boot, boot.acpi().expect("retained Q35 ACPI"));

        #[cfg(target_arch = "riscv64")]
        {
            native::check(boot);
        }
        #[cfg(target_os = "uefi")]
        if option_env!("LIMEN_MEMORY_MEASUREMENT").is_some() {
            unsafe { WATERMARK = Some(stack::Watermark::paint(boot.stack_range())); }
            native::check(boot, measured_complete)
        } else {
            native::check(boot, guest::finish)
        }
    },
}
