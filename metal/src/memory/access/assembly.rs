//! Static RAM publication and device ordering selection for a final Image.
//!
//! The actual RAM domain determines the writer and cache providers. Their
//! safety contracts live in [`crate::memory::cache`]; retained range consumers
//! use [`super::treaty::ram`] without selecting or replacing the provider.
//! Device ordering binds a [`crate::memory::register::DeviceBarrier`] provider;
//! register consumers retain their original mapping and completion duties.

pub use crate::{limen_cache_publication, limen_device_barrier, limen_instruction_publication};

/// Select the linked Image's device barrier.
#[macro_export]
macro_rules! limen_device_barrier {
    ($barrier:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_DEVICE_BARRIER: $crate::memory::register::DeviceBarrierOperation =
            $crate::memory::register::DeviceBarrierOperation::new::<$barrier>();
    };
}

/// Bind the writer operation for the Image's actual executable RAM domain.
#[macro_export]
macro_rules! limen_instruction_publication {
    ($operations:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_INSTRUCTION_PUBLICATION: unsafe fn(*const u8, usize) =
            <$operations as $crate::memory::cache::InstructionPublication>::publish;
    };
}

/// Select the admitted native cache publication for the linked Image.
#[macro_export]
macro_rules! limen_cache_publication {
    ($operations:ty) => {
        $crate::limen_instruction_publication!($operations);
        #[unsafe(no_mangle)]
        static LIMEN_CACHE_PUBLICATION: $crate::memory::cache::PublicationSet =
            $crate::memory::cache::PublicationSet::new::<$operations>();
    };
}
