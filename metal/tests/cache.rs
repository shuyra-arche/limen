//! An independent link boundary for the full Cache binding. The contracts
//! suite keeps its instruction-only binding in a different executable.
//! This Host fixture checks dispatch and coordinates, not instruction fetch,
//! device-walker visibility, or any controller's completion.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use core::{
    mem::MaybeUninit,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};
use metal::{
    memory::{
        access::treaty::{ram::MappedRange, register::synchronize_device},
        cache::{Publication, PublicationSet},
        register::DeviceBarrier,
    },
    model::{ByteLength, PhysicalAddress},
};

struct HostOrdering;
static BARRIERS: AtomicUsize = AtomicUsize::new(0);

unsafe impl DeviceBarrier for HostOrdering {
    fn synchronize() {
        unsafe { core::arch::asm!("mfence", options(nostack, preserves_flags)) };
        BARRIERS.fetch_add(1, SeqCst);
    }
}

metal::memory::access::assembly::limen_device_barrier!(HostOrdering);

struct HostCache;
static INSTRUCTIONS: AtomicUsize = AtomicUsize::new(0);
static DEVICE: AtomicUsize = AtomicUsize::new(0);
static START: AtomicUsize = AtomicUsize::new(0);
static LENGTH: AtomicUsize = AtomicUsize::new(0);

// The fixture uses exclusively borrowed coherent Host RAM. Order its writes
// before recording each dispatch; no instruction fetch or device walk is issued.
unsafe impl Publication for HostCache {
    unsafe fn instructions(start: *const u8, bytes: usize) {
        unsafe { core::arch::asm!("mfence", options(nostack)) };
        START.store(start.addr(), SeqCst);
        LENGTH.store(bytes, SeqCst);
        INSTRUCTIONS.fetch_add(1, SeqCst);
    }

    unsafe fn device(start: *const u8, bytes: usize) {
        unsafe { core::arch::asm!("mfence", options(nostack)) };
        START.store(start.addr(), SeqCst);
        LENGTH.store(bytes, SeqCst);
        DEVICE.fetch_add(1, SeqCst);
    }
}

metal::memory::access::assembly::limen_cache_publication!(HostCache);

#[test]
fn full_cache_binding_routes_the_writer_and_each_table_operation() {
    unsafe extern "Rust" {
        safe static LIMEN_CACHE_PUBLICATION: PublicationSet;
    }

    let mut bytes = [MaybeUninit::new(0x5a); 32];
    let expected = bytes.as_ptr().addr() + 7;
    // Synthetic physical coordinate; dispatch must preserve the virtual borrow.
    let physical = PhysicalAddress::new(0x2000)
        .range(ByteLength::new(32))
        .unwrap();
    let mapping = unsafe { MappedRange::new(physical, &mut bytes) }.unwrap();
    let (_, mut code) = mapping.split(ByteLength::new(7)).ok().unwrap();

    code.publish_image();
    assert_eq!(INSTRUCTIONS.load(SeqCst), 1);
    assert_eq!(DEVICE.load(SeqCst), 0);
    assert_eq!(START.load(SeqCst), expected);
    assert_eq!(LENGTH.load(SeqCst), 25);

    // Read the emitted operation table as an explicit consumer. The mapping
    // retains the original RAM borrow throughout these bounded subranges.
    let start = code.bytes().as_ptr().cast::<u8>();
    unsafe { LIMEN_CACHE_PUBLICATION.instructions(start.add(2), 13) };
    assert_eq!(INSTRUCTIONS.load(SeqCst), 2);
    assert_eq!(DEVICE.load(SeqCst), 0);
    assert_eq!(START.load(SeqCst), expected + 2);
    assert_eq!(LENGTH.load(SeqCst), 13);

    unsafe { LIMEN_CACHE_PUBLICATION.device(start.add(4), 9) };
    assert_eq!(INSTRUCTIONS.load(SeqCst), 2);
    assert_eq!(DEVICE.load(SeqCst), 1);
    assert_eq!(START.load(SeqCst), expected + 4);
    assert_eq!(LENGTH.load(SeqCst), 9);
    assert_eq!(BARRIERS.load(SeqCst), 0);
    synchronize_device();
    assert_eq!(BARRIERS.load(SeqCst), 1);
    assert_eq!(INSTRUCTIONS.load(SeqCst), 2);
    assert_eq!(DEVICE.load(SeqCst), 1);
    assert_eq!(code.bytes().as_ptr().addr(), expected);
}
