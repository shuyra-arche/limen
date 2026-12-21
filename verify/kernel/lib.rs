//! Kernel sources linked by the native verification images.
#![no_std]

macro_rules! native_fixture {
    (@inspect $inspect:path, ($($arg:ident),*)) => {$inspect($($arg),*)};
    (@observe $body:block) => {$body};
    ($module:item) => {
        #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
        $module
    };
}

#[path = "../../server/src/basis/mod.rs"]
pub mod basis;
#[path = "../../server/src/care.rs"]
pub mod care;
#[path = "../../server/src/cross/mod.rs"]
pub mod cross;
#[path = "../../server/src/custody/mod.rs"]
pub mod custody;
#[path = "../../server/src/entry/mod.rs"]
pub mod entry;
#[path = "../../server/src/lane.rs"]
mod lane;
#[path = "../../server/src/span.rs"]
pub mod span;
#[path = "../../server/src/units/mod.rs"]
pub mod units;
#[path = "../../server/src/utils/mod.rs"]
pub mod utils;

#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
#[path = "../../server/tests/basis/mapping/mod.rs"]
pub mod verification;
