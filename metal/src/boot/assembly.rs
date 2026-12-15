//! Resident major materials for one linked Image.
//!
//! Runtime admission retains the original materials and delivers
//! [`super::treaty::Admission`] to its receiver. Static processor and
//! translation selections can be made separately.

/// Define the original resident Major material and its SBI arrival.
/// The Image supplies the protection, firmware transport, storage and receiver.
/// Bind the required machine providers and native SBI entry separately.
#[cfg(limen_handoff = "sbi")]
#[macro_export]
macro_rules! limen_riscv_material {
    (stack: $bytes:expr, supply: $supply:ty, protection: $masking:ty, firmware: $firmware:ty,
     receive: $receive:path $(,)?) => {
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_MAJOR: $crate::processor::entry::riscv64::MajorArrival =
            $crate::boot::treaty::riscv_arrive;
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

/// Define Major materials and the associated static providers together.
/// Existing Images may continue to select them through this entry.
#[cfg(limen_handoff = "sbi")]
#[macro_export]
macro_rules! limen_riscv_major {
    (stack: $bytes:expr, supply: $supply:ty, protection: $masking:ty, firmware: $firmware:ty,
     registers: $registers:ty, mmu: $mmu:ty, startup: $startup:ty, terminal: $terminal:ty, receive: $receive:path $(,)?) => {
        $crate::limen_processor_registers!($registers);
        $crate::limen_riscv_translation!($mmu);
        $crate::limen_riscv_startup!($startup);
        $crate::limen_riscv_terminal!($terminal);
        $crate::limen_riscv_material!(
            stack: $bytes,
            supply: $supply,
            protection: $masking,
            firmware: $firmware,
            receive: $receive,
        );
    };
}

#[cfg(limen_handoff = "sbi")]
pub use crate::{limen_riscv_major, limen_riscv_material};
