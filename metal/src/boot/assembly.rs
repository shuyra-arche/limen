//! Resident major materials and static provider selection for one linked Image.
//!
//! The Image owns these selections and storage. Runtime admission retains the
//! original materials and delivers [`super::treaty::Admission`] to its receiver.
//! The major construction macro remains available at the crate root.

/// Define the major materials required by the RV64 image entry ABI.
/// Pair these selections with the Platform's native SBI major entry.
#[cfg(limen_handoff = "sbi")]
#[macro_export]
macro_rules! limen_riscv_major {
    (stack: $bytes:expr, supply: $supply:ty, protection: $masking:ty, firmware: $firmware:ty,
     registers: $registers:ty, mmu: $mmu:ty, startup: $startup:ty, terminal: $terminal:ty, receive: $receive:path $(,)?) => {
        $crate::limen_processor_registers!($registers);
        $crate::limen_riscv_translation!($mmu);
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_MAJOR: $crate::processor::entry::riscv64::MajorArrival =
            $crate::boot::treaty::riscv_arrive;
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_STARTUP: $crate::processor::entry::riscv64::StartupSet =
            $crate::processor::assembly::riscv_startup::<$startup>();
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_TERMINAL: $crate::processor::entry::riscv64::TerminalSet =
            $crate::processor::assembly::riscv_terminal::<$terminal>();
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
                $crate::firmware::sbi::Call::new::<$firmware>(),
            );
    };
}

#[cfg(limen_handoff = "sbi")]
pub use crate::limen_riscv_major;
