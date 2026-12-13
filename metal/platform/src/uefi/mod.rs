//! Firmware-owned inputs and the retained boot-services handoff.

use ::uefi::{
    Status,
    boot::{self, PAGE_SIZE},
    mem::memory_map::{MemoryMap, MemoryMapOwned, MemoryType},
    proto::loaded_image::LoadedImage,
    table::cfg::ConfigTableEntry,
};
use core::ops::Range;

#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::cache::Cache as CacheMaintenance;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::chrono::VirtualCounter as CounterRegister;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::device::Barrier as DeviceBarrier;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::firmware::ArmSmccc as PsciTransport;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::interrupt::gic::SystemRegisters as GicCpuRegisters;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::interrupt::timer::VirtualComparator;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::mmu::Translation as MmuRegisters;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::processor::Native as ProcessorMasking;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::processor::execution::El1Execution;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::processor::local::Registers as ProcessorRegisters;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::processor::startup::El1Startup;
#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::processor::terminal::El1Terminal;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::chrono::Tsc as CounterRegister;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::interrupt::xapic::LocalRegisters as XapicRegisters;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::mmu::Translation as MmuRegisters;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::processor::Native as ProcessorMasking;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::processor::execution::LongModeExecution;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::processor::local::Registers as ProcessorRegisters;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::processor::startup::LongModeStartup;
#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::processor::terminal::LongModeTerminal;

mod devicetree;
pub use devicetree::copy_device_tree;

/// Read the executing processor identifier used at the selected firmware entry.
///
/// # Safety
/// The image is running at the AArch64 firmware EL1 or the x86_64 legacy
/// APIC entry. The Server still qualifies the processor at its native entry.
#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
pub unsafe fn boot_processor() -> usize {
    #[cfg(target_arch = "aarch64")]
    return unsafe { metal_aarch64::processor::local::affinity() };
    #[cfg(target_arch = "x86_64")]
    return metal_x86_64::processor::local::initial_apic_id();
}

/// Read the image extent while the loader's identity map is still in effect.
pub fn loaded_image() -> Result<Range<u64>, Status> {
    let loaded = boot::open_protocol_exclusive::<LoadedImage>(boot::image_handle())
        .map_err(|error| error.status())?;
    let (base, bytes) = loaded.info();
    let start = base.addr() as u64;
    let end = start
        .checked_add(bytes)
        .filter(|end| *end > start)
        .ok_or(Status::COMPROMISED_DATA)?;
    Ok(start..end)
}

/// Locate the unique ACPI 2 root supplied by this firmware.
pub fn acpi_root() -> Option<u64> {
    ::uefi::system::with_config_table(|entries| {
        let mut roots = entries
            .iter()
            .filter(|entry| entry.guid == ConfigTableEntry::ACPI2_GUID);
        let root = roots.next()?.address;
        (!root.is_null() && roots.next().is_none()).then(|| root.addr() as u64)
    })
}

/// The original final UEFI descriptor buffer.
pub struct FinalMap(MemoryMapOwned);

impl FinalMap {
    /// Exit the boot services exactly once and retain their final map.
    ///
    /// # Safety
    /// This is the trusted image's final firmware handoff. Keep the loader's
    /// identity mappings and the original ACPI Reclaim and NVS pages readable,
    /// immutable and reserved until `FinalMap` and its borrows are finished.
    pub unsafe fn exit_boot_services() -> Self {
        Self(unsafe { boot::exit_boot_services(None) })
    }

    pub fn descriptors(&self) -> &[u8] {
        self.0.buffer()
    }

    pub fn stride(&self) -> usize {
        self.0.meta().desc_size
    }

    pub fn version(&self) -> u32 {
        self.0.meta().desc_version
    }

    /// Read exactly a retained, identity-mapped range of ACPI data.
    pub fn read_acpi(&self, range: Range<u64>) -> Option<&[u8]> {
        let length = usize::try_from(range.end.checked_sub(range.start)?).ok()?;
        let address = usize::try_from(range.start).ok()?;
        if address == 0 || length == 0 || length > isize::MAX as usize {
            return None;
        }
        let source = self.0.entries().find(|descriptor| {
            matches!(
                descriptor.ty,
                MemoryType::ACPI_RECLAIM | MemoryType::ACPI_NON_VOLATILE
            ) && descriptor.phys_start <= range.start
                && descriptor
                    .page_count
                    .checked_mul(PAGE_SIZE as u64)
                    .and_then(|length| descriptor.phys_start.checked_add(length))
                    .is_some_and(|limit| range.end <= limit)
        })?;
        if source.virt_start != 0 {
            return None;
        }
        // The handoff retains these original pages under the identity map.
        Some(unsafe {
            core::slice::from_raw_parts(core::ptr::with_exposed_provenance(address), length)
        })
    }
}

#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::device::Barrier as DeviceBarrier;

#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::limen_virtual_comparator;

#[cfg(target_arch = "aarch64")]
pub use metal_aarch64::limen_gic_cpu_registers;

#[cfg(target_arch = "x86_64")]
pub use metal_x86_64::limen_xapic_registers;
