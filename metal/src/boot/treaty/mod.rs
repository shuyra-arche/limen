//! Trusted image entry and early diagnostics.

use crate::{
    boot::handoff::{Descriptions, Facts},
    model::PhysicalRange,
    processor::treaty::{ProcessorId, Terminal},
};
use core::ops::Range;

/// Original firmware facts alongside the hardware use admitted by Metal.
pub struct Admission<'a> {
    pub processor: ProcessorId,
    pub terminal: Terminal,
    pub stack: Range<usize>,
    pub facts: Facts<'a>,
    pub descriptions: &'a Descriptions<'a>,
    pub(in crate::boot) physical_stacks: [PhysicalRange; 2],
    pub major: crate::processor::treaty::Major,
}

impl Admission<'_> {
    pub fn physical_stacks(&self) -> [PhysicalRange; 2] {
        self.physical_stacks
    }
}

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use crate::boot::handoff::DescriptionStorage;
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use crate::processor::treaty::Console;
#[cfg(limen_handoff = "uefi")]
use crate::{firmware::uefi::Loader, processor::executor::startup::major as startup};
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use core::fmt::Write;

#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use crate::firmware::sbi::Call as SbiCall;
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use crate::processor::Masking;
#[cfg(limen_handoff = "sbi")]
#[doc(hidden)]
pub use crate::processor::entry::riscv64::{MajorArrival, StartupSet, TerminalSet};
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use crate::processor::executor::local::{
    self, ProcessorLocalStorage,
    stack::{Stack, StackExtent},
};

/// Resident materials supplied by the trusted image for its major CPU.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub struct MajorMaterial {
    pub(in crate::boot) receive: fn(Admission<'_>) -> !,
    pub(in crate::boot) stack: StackExtent,
    pub(in crate::boot) local: local::Material,
    pub(in crate::boot) descriptions: DescriptionStorage,
    #[cfg(limen_handoff = "sbi")]
    sbi: SbiCall,
}

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
impl MajorMaterial {
    pub const fn new<const BYTES: usize, S: local::LocalSupply, M: Masking>(
        stack: &'static Stack<BYTES>,
        local: &'static ProcessorLocalStorage<S, M>,
        receive: fn(Admission<'_>) -> !,
        #[cfg(limen_handoff = "sbi")] sbi: SbiCall,
    ) -> Self {
        Self {
            receive,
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
pub(crate) fn sbi_transport() -> SbiCall {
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
    (stack: $bytes:expr, supply: $supply:ty, protection: $masking:ty, firmware: $firmware:ty,
     registers: $registers:ty, mmu: $mmu:ty, startup: $startup:ty, terminal: $terminal:ty, receive: $receive:path $(,)?) => {
        $crate::limen_processor_registers!($registers);
        $crate::limen_mmu_maintenance!($mmu);
        $crate::limen_mmu_root!($mmu);
        $crate::limen_riscv_translation!($mmu);
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_MAJOR: $crate::boot::treaty::MajorArrival =
            $crate::boot::treaty::riscv_arrive;
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_STARTUP: $crate::boot::treaty::StartupSet =
            $crate::processor::treaty::riscv_startup::<$startup>();
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_TERMINAL: $crate::boot::treaty::TerminalSet =
            $crate::processor::treaty::riscv_terminal::<$terminal>();
        #[unsafe(link_section = ".bss.limen_major_stack")]
        static LIMEN_MAJOR_STACK: $crate::processor::treaty::Stack<{ $bytes }> =
            $crate::processor::treaty::Stack::new();
        static LIMEN_MAJOR_LOCAL: $crate::processor::treaty::ProcessorLocalStorage<
            $supply,
            $masking,
        > = $crate::processor::treaty::ProcessorLocalStorage::with_idle(<$supply>::new());
        #[unsafe(no_mangle)]
        static LIMEN_MAJOR_MATERIAL: $crate::boot::treaty::MajorMaterial =
            $crate::boot::treaty::MajorMaterial::new(
                &LIMEN_MAJOR_STACK,
                &LIMEN_MAJOR_LOCAL,
                $receive,
                $crate::boot::treaty::SbiCall::new::<$firmware>(),
            );
    };
}

/// Obtain early output when supplied by the boot environment.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub fn console() -> Option<Console> {
    Terminal::early().console()
}

/// Write a best-effort diagnostic.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub fn write(message: &str) {
    if let Some(mut console) = console() {
        let _ = console.write_str(message);
    }
}

/// Request platform termination and park if the request returns.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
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
