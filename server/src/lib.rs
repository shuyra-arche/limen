#![no_std]

// Native guests supply the owner-local fixtures in their own crate root.
macro_rules! native_fixture {
    (@inspect $inspect:path, ($($arg:ident),*)) => {($($arg),*)};
    (@observe $body:block) => {};
    ($module:item) => {};
}

pub mod basis;
pub mod care;
pub mod cross;
pub mod custody;
pub mod entry;
mod lane;
pub mod span;
pub mod units;
pub mod utils;

#[cfg(test)]
extern crate std;
