//! Retained byte access, register windows and command completion.

pub use crate::memory::command;
pub mod ram;
pub mod register;

#[doc(hidden)]
pub use crate::memory::cache::PublicationSet;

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
        static LIMEN_CACHE_PUBLICATION: $crate::memory::access::treaty::PublicationSet =
            $crate::memory::access::treaty::PublicationSet::new::<$operations>();
    };
}
