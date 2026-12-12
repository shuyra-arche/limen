//! Facts retained from the firmware handoff.

pub mod sbi;
#[cfg(not(limen_handoff = "sbi"))]
pub mod uefi;

#[cfg(limen_handoff = "sbi")]
pub(super) use self::sbi as selected;
#[cfg(limen_handoff = "uefi")]
pub(super) use self::uefi as selected;

// The actual handoff supplies the early diagnostic capability. Terminal
// consumes that operation without selecting a firmware protocol itself.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub(crate) use selected::terminal_for_trap;

use crate::model::PhysicalRange;
use crate::{
    description::{
        acpi::Acpi,
        devicetree::{self, memory::DtbMemory},
    },
    firmware::uefi::map::FirmwareMap,
};

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi", test))]
use core::{
    cell::UnsafeCell,
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
};

pub struct Facts<'a> {
    pub image: PhysicalRange,
    pub firmware_map: Option<FirmwareMap<'a>>,
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub map_storage: Option<PhysicalRange>,
}

/// Parsed firmware descriptions with the lifetime of their original inputs.
pub struct Descriptions<'a> {
    #[cfg(limen_handoff = "sbi")]
    pub cpus: Option<crate::processor::treaty::RiscvCpus<'a>>,
    #[cfg(limen_handoff = "sbi")]
    pub sbi: Option<crate::firmware::treaty::sbi::SbiServices>,
    pub device_tree: Option<devicetree::DeviceTree<'a>>,
    pub device_tree_physical: Option<PhysicalRange>,
    pub memory: Option<DtbMemory>,
    // The parser bounds its retained table directory; a missing description
    // is a runtime fact, not a property of the selected ISA.
    pub acpi: Option<Acpi<'a>>,
}

impl Descriptions<'_> {
    pub const fn new() -> Self {
        Self {
            #[cfg(limen_handoff = "sbi")]
            cpus: None,
            #[cfg(limen_handoff = "sbi")]
            sbi: None,
            device_tree: None,
            device_tree_physical: None,
            memory: None,
            acpi: None,
        }
    }
}

/// Major-image storage for the retained parsed descriptions.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi", test))]
pub(super) struct DescriptionStorage {
    claimed: AtomicBool,
    value: UnsafeCell<MaybeUninit<Descriptions<'static>>>,
}

// Exactly one claimant initializes the storage. No operation can mutate
// the descriptions after a borrow has been handed to the consumer.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi", test))]
unsafe impl Sync for DescriptionStorage {}

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi", test))]
impl DescriptionStorage {
    pub(super) const fn new() -> Self {
        Self {
            claimed: AtomicBool::new(false),
            value: UnsafeCell::new(MaybeUninit::uninit()),
        }
    }

    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub(super) fn range(&self) -> core::ops::Range<usize> {
        let start = core::ptr::from_ref(self);
        start.addr()..start.wrapping_add(1).addr()
    }

    pub(super) fn retain<'a, T>(
        &'static self,
        prepare: impl FnOnce(&mut Descriptions<'a>) -> Option<T>,
    ) -> Option<(T, &'a Descriptions<'a>)> {
        if self.claimed.swap(true, Ordering::Relaxed) {
            return None;
        }

        // Only the slot has static residence. Interpret the same storage
        // with the original firmware borrows selected by this preparation,
        // and never access it as a Descriptions<'static> afterward.
        let value = self.value.get().cast::<Descriptions<'a>>();
        unsafe { value.write(Descriptions::new()) };
        let result = prepare(unsafe { &mut *value })?;
        Some((result, unsafe { &*value }))
    }
}

#[cfg(test)]
#[path = "../../../tests/platform/handoff/storage.rs"]
mod tests;

// The boot protocol's trusted entry relationship establishes physical
// correspondence, whether Bare or identity translated. This helper checks only
// the numeric extent; callers must supply the original qualified address range.
pub(super) unsafe fn identity_extent(range: core::ops::Range<usize>) -> Option<PhysicalRange> {
    use crate::model::PhysicalAddress;

    PhysicalRange::new(
        PhysicalAddress::new(range.start as u64),
        PhysicalAddress::new(range.end as u64),
    )
}
