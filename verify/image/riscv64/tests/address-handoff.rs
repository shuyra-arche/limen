#![no_std]
#![no_main]
#![feature(custom_test_frameworks)]
#![test_runner(harness)]
#![reexport_test_harness_main = "collected"]

use core::fmt::Write;
use guest::{Boot, platform};
use limen_server::metal::platform::boot::treaty::address::{Image, Reject, STABLE, Tables};

#[path = "../../../../server/tests/entry/boot/sbi/address.rs"]
mod witness;

static mut TABLES: Tables = Tables::empty();

unsafe extern "C" {
    static _kernel_base: u8;
    static _limen_low_edge: u8;
    static limen_test_image_entry: u8;
    static limen_test_read_only: u8;
    static limen_test_writable: u8;
}

guest::entry! {
    platform: platform::Platform::native(1),
    major: (32 * 1024, 5),
    test: |boot| check(boot),
}

fn check(boot: Boot<'_>) -> ! {
    let layout = Image {
        // These are linker aliases, not distinct Rust allocations. Keep their
        // numerical equality outside the optimizer's static object reasoning.
        low_entry: core::hint::black_box((&raw const limen_test_image_entry).addr()),
        low_read_only: (&raw const limen_test_read_only).addr(),
        low_writable: (&raw const limen_test_writable).addr(),
        stable_load: (&raw const _limen_low_edge).addr(),
        stable_entry: STABLE,
        stable_vector: STABLE + 0x100,
    };
    assert_eq!(layout.low_entry, (&raw const _kernel_base).addr());
    let image = boot.image();
    let stack = boot.stack_range();
    let description = boot.device_tree().expect("actual firmware DTB");
    let expected =
        unsafe { core::ptr::with_exposed_provenance::<u64>(description.start).read_volatile() };
    let bytes = expected.to_ne_bytes();
    assert_eq!(&bytes[..4], &0xd00d_feedu32.to_be_bytes());
    assert_eq!(
        u32::from_be_bytes(bytes[4..8].try_into().unwrap()) as usize,
        description.len()
    );
    if let Some(mut console) = limen_server::metal::platform::boot::treaty::console() {
        let _ = writeln!(
            console,
            "M1 SBI image={:#x}..{:#x} run-pa={:#x} run-va={:#x} dtb-pa={:#x}..{:#x} word={:#x}",
            image.start().get(),
            image.end().get(),
            layout.stable_load,
            layout.stable_entry,
            description.start,
            description.end,
            expected
        );
    }
    let mut bad_entry = layout.clone();
    bad_entry.low_entry += 4;
    let mut bad_range = layout.clone();
    bad_range.stable_load = usize::MAX & !0xfff;
    let mut bad_vector = layout.clone();
    bad_vector.stable_vector = STABLE + 0x2000;
    let mut bad_permissions = layout.clone();
    bad_permissions.low_writable = bad_permissions.low_read_only;
    for (candidate, dtb, expected) in [
        (bad_entry, description.clone(), Reject::Entry),
        (bad_range, description.clone(), Reject::Geometry),
        (bad_vector, description.clone(), Reject::Entry),
        (bad_permissions, description.clone(), Reject::Geometry),
        (layout.clone(), 0x9000_0ff8..0x9000_1020, Reject::Geometry),
        (
            layout.clone(),
            layout.stable_load + 0x2000..layout.stable_load + 0x2008,
            Reject::Overlap,
        ),
    ] {
        let tables = unsafe { &mut *(&raw mut TABLES) };
        assert!(matches!(
            unsafe { candidate.prepare(image, dtb, stack.clone(), tables) },
            Err(error) if error == expected
        ));
        assert_eq!(
            unsafe { core::ptr::read_volatile((&raw const TABLES).cast::<u64>()) },
            0
        );
    }
    let tables = unsafe { &mut *(&raw mut TABLES) };
    let ready = unsafe { layout.prepare(image, description, stack, tables) }
        .unwrap_or_else(|error| panic!("address handoff preparation: {error:?}"));

    // No old Boot borrow or Local/Turn guard crosses the native transfer.
    match unsafe { ready.enter(expected, [0; 2]) } {
        Ok(never) => match never {},
        Err(error) => panic!("address handoff machine: {error:?}"),
    }
}
