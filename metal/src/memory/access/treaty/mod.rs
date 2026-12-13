//! Retained byte access, register windows and command completion.

pub use crate::memory::command;
pub mod ram;
pub mod register;

#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[doc(hidden)]
pub use crate::memory::cache::PublicationSet;

/// Select the admitted native cache publication for the linked Image.
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_cache_publication {
    ($operations:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_CACHE_PUBLICATION: $crate::memory::access::treaty::PublicationSet =
            $crate::memory::access::treaty::PublicationSet::new::<$operations>();
    };
}
