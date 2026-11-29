use core::ptr::{self, NonNull};

#[cfg(target_arch = "riscv64")]
use limen_server::entry::boot::{Boot, Condition, Retirement};
use limen_server::metal::memory::access::treaty::ram::MappedRange;
use limen_treaty::model::{PhysicalAddress, PhysicalRange};

pub(super) fn extent(start: u64, end: u64) -> PhysicalRange {
    PhysicalRange::new(PhysicalAddress::new(start), PhysicalAddress::new(end)).unwrap()
}

// The boot guest reserves this test-only RAM window in the bare virt fixture.
// It is outside the image, both startup stacks, OpenSBI and the retained DTB.
// No minor or DMA-capable guest driver has run and satp is still zero. The
// resident stack is permanent for this guest and stays excluded.
#[cfg(target_arch = "riscv64")]
pub(super) fn retirement(boot: &Boot<'_>, physical: PhysicalRange) -> Retirement {
    let exclusions = boot.exclusions();
    assert!(
        exclusions
            .entries()
            .all(|entry| !entry.physical.overlaps(physical))
    );
    assert!(
        boot.dtb_memory()
            .unwrap()
            .ram()
            .any(|ram| ram.covers(physical))
    );

    assert_bare();
    let mut retirement = Retirement::new(physical);
    unsafe {
        retirement.record(Condition::NoEarlyBorrow);
        // The private fixture has no previous translated use of this scope.
        // The current SATP observation alone would not establish that fact.
        retirement.record(Condition::NoOldTranslationUse);
        retirement.record(Condition::DevicesIsolated);
    }
    retirement
}

#[cfg(target_arch = "riscv64")]
pub(super) fn assert_bare() {
    let satp: usize;
    unsafe {
        core::arch::asm!("csrr {value}, satp", value = out(reg) satp, options(nomem, nostack));
    }
    assert_eq!(satp, 0);
}

/// The caller owns the entire extent, preserves the actual equal-address CPU
/// relationship and excludes other software and devices for the borrow's lifetime.
pub(super) unsafe fn mapped(physical: PhysicalRange) -> MappedRange<'static> {
    // This guest-owned machine RAM is outside any Rust allocation. The
    // platform supplies a live writable equal-address relationship.
    let start = usize::try_from(physical.start().get()).unwrap();
    let base = NonNull::new(ptr::with_exposed_provenance_mut(start)).unwrap();
    unsafe { MappedRange::from_identity(physical, base) }.unwrap()
}
