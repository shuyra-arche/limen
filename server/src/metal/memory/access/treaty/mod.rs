//! Retained byte access, register windows and command completion.

pub use metal::memory::command;
pub mod ram;
pub mod register;

#[cfg(all(limen_target, target_arch = "aarch64"))]
#[doc(hidden)]
pub use metal::memory::cache::PublicationSet;

/// Select the admitted native cache publication for the linked Image.
#[cfg(all(limen_target, target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_cache_publication {
    ($operations:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_CACHE_PUBLICATION: $crate::metal::memory::access::treaty::PublicationSet =
            $crate::metal::memory::access::treaty::PublicationSet::new::<$operations>();
    };
}
