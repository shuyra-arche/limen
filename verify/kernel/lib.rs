//! Kernel sources linked by the native verification images.
#![no_std]

macro_rules! native_fixture {
    ($module:item) => {
        #[cfg(limen_target)]
        $module
    };
}

#[path = "../../server/src/allocator/mod.rs"]
pub mod allocator;
#[path = "../../server/src/basis/mod.rs"]
pub mod basis;
#[path = "../../server/src/cross/mod.rs"]
pub mod cross;
#[path = "../../server/src/entry/mod.rs"]
pub mod entry;
#[path = "../../server/src/identity/mod.rs"]
pub(crate) mod identity;
#[path = "../../server/src/index.rs"]
pub(crate) mod index;
#[path = "../../server/src/sync/mod.rs"]
pub mod sync;

#[cfg(limen_target)]
#[path = "../../server/tests/basis/nest/mod.rs"]
pub mod verification;
