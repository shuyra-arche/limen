//! Trusted image entry and early diagnostics.

#[cfg(limen_handoff = "sbi")]
pub mod address;

#[cfg(limen_target)]
pub(crate) use super::admission::Admission;

#[cfg(limen_target)]
pub(super) fn deliver(admission: Admission<'_>) -> ! {
    unsafe { limen_major_admitted(admission) }
}

#[cfg(limen_target)]
unsafe extern "Rust" {
    fn limen_major_admitted(admission: Admission<'_>) -> !;
}

#[cfg(limen_target)]
use crate::metal::platform::handoff::DescriptionStorage;
#[cfg(limen_target)]
use crate::metal::processor::treaty::{Console, Terminal};
#[cfg(limen_handoff = "uefi")]
use crate::metal::{
    platform::firmware::uefi::Loader, processor::executor::startup::major as startup,
};
#[cfg(limen_target)]
use core::fmt::Write;

#[cfg(limen_target)]
use crate::metal::processor::executor::local::{
    self, ProcessorLocalStorage,
    stack::{Stack, StackExtent},
};
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal::firmware::sbi::Call as SbiCall;
#[cfg(limen_target)]
use metal::processor::Masking;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use metal::processor::entry::riscv64::{MajorArrival, StartupSet, TerminalSet};

/// Resident materials supplied by the trusted image for its major CPU.
#[cfg(limen_target)]
pub struct MajorMaterial {
    pub(in crate::metal::platform::boot) stack: StackExtent,
    pub(in crate::metal::platform::boot) local: local::Material,
    pub(in crate::metal::platform::boot) descriptions: DescriptionStorage,
    #[cfg(limen_handoff = "sbi")]
    sbi: SbiCall,
}

#[cfg(limen_target)]
impl MajorMaterial {
    pub const fn new<const BYTES: usize, const N: usize, M: Masking>(
        stack: &'static Stack<BYTES>,
        local: &'static ProcessorLocalStorage<N, M>,
        #[cfg(limen_handoff = "sbi")] sbi: SbiCall,
    ) -> Self {
        Self {
            stack: stack.extent(),
            local: local.material(),
            descriptions: DescriptionStorage::new(),
            #[cfg(limen_handoff = "sbi")]
            sbi,
        }
    }
}

#[cfg(limen_handoff = "sbi")]
unsafe extern "Rust" {
    pub(crate) static LIMEN_MAJOR_MATERIAL: MajorMaterial;
}

#[cfg(limen_handoff = "sbi")]
pub(in crate::metal::platform) fn sbi_transport() -> SbiCall {
    // Read only the immutable, initialized Image selection. Terminal traps
    // may use this call endpoint before clearing BSS or installing an Executor.
    unsafe { LIMEN_MAJOR_MATERIAL.sbi }
}

/// # Safety
/// Requires the original SBI handoff, early terminal and BSS-cleared major stack.
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub unsafe extern "C" fn riscv_arrive(hart: usize, dtb: usize, stack: usize) -> ! {
    unsafe {
        super::admission::start(
            hart,
            core::ptr::with_exposed_provenance(dtb),
            stack,
            &LIMEN_MAJOR_MATERIAL,
        )
    }
}

/// Define the major materials required by the RV64 image entry ABI.
/// Pair these selections with the Platform's native SBI major entry.
#[cfg(limen_handoff = "sbi")]
#[macro_export]
macro_rules! limen_riscv_major {
    (stack: $bytes:expr, nodes: $nodes:expr, protection: $masking:ty, firmware: $firmware:ty,
     registers: $registers:ty, mmu: $mmu:ty, startup: $startup:ty, terminal: $terminal:ty $(,)?) => {
        $crate::limen_processor_registers!($registers);
        $crate::limen_mmu_maintenance!($mmu);
        $crate::limen_mmu_root!($mmu);
        $crate::limen_riscv_translation!($mmu);
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_MAJOR: $crate::metal::platform::boot::treaty::MajorArrival =
            $crate::metal::platform::boot::treaty::riscv_arrive;
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_STARTUP: $crate::metal::platform::boot::treaty::StartupSet =
            $crate::metal::processor::treaty::riscv_startup::<$startup>();
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_TERMINAL: $crate::metal::platform::boot::treaty::TerminalSet =
            $crate::metal::processor::treaty::riscv_terminal::<$terminal>();
        #[unsafe(link_section = ".bss.limen_major_stack")]
        static LIMEN_MAJOR_STACK: $crate::metal::processor::treaty::Stack<{ $bytes }> =
            $crate::metal::processor::treaty::Stack::new();
        static LIMEN_MAJOR_LOCAL: $crate::metal::processor::treaty::ProcessorLocalStorage<
            { $nodes },
            $masking,
        > = $crate::metal::processor::treaty::ProcessorLocalStorage::with_idle(
            $crate::metal::sync::treaty::Supply::new(),
        );
        #[unsafe(no_mangle)]
        static LIMEN_MAJOR_MATERIAL: $crate::metal::platform::boot::treaty::MajorMaterial =
            $crate::metal::platform::boot::treaty::MajorMaterial::new(
                &LIMEN_MAJOR_STACK,
                &LIMEN_MAJOR_LOCAL,
                $crate::metal::platform::boot::treaty::SbiCall::new::<$firmware>(),
            );
    };
}

/// Obtain early output when supplied by the boot environment.
#[cfg(limen_target)]
pub fn console() -> Option<Console> {
    Terminal::early().console()
}

/// Write a best-effort diagnostic.
#[cfg(limen_target)]
pub fn write(message: &str) {
    if let Some(mut console) = console() {
        let _ = console.write_str(message);
    }
}

/// Request platform termination and park if the request returns.
#[cfg(limen_target)]
pub fn shutdown(success: bool) -> ! {
    Terminal::early().shutdown(success)
}

/// Hand off a loaded image after successful ExitBootServices.
///
/// # Safety
/// Run once on the major CPU in ring 0 with paging (x86) or non-secure EL1 (Arm).
/// The image must exclusively supply this stack and local storage for the
/// major CPU and ensure it can hold the complete boot and platform callback.
/// Keep the image and identity mappings reserved. The loader and its ACPI
/// read function must remain valid through admission. Descriptor, DTB and
/// ACPI bytes used by admitted consumers remain independently reserved for
/// those borrows.
#[cfg(limen_handoff = "uefi")]
pub unsafe fn major(
    processor: usize,
    loader: &Loader<'_>,
    terminal: &'static Terminal,
    material: &'static MajorMaterial,
) -> ! {
    terminal.install_early();
    unsafe { startup::enter(processor, loader, material.stack.top(), material) }
}
