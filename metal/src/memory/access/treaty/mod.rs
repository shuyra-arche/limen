//! Retained byte access, register windows and command completion.

pub use crate::memory::command;
pub mod ram;
pub mod register;

#[doc(hidden)]
pub use crate::memory::cache::PublicationSet;

/// Select the admitted native cache publication for the linked Image.
#[macro_export]
macro_rules! limen_cache_publication {
    ($operations:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_CACHE_PUBLICATION: $crate::memory::access::treaty::PublicationSet =
            $crate::memory::access::treaty::PublicationSet::new::<$operations>();
    };
}
