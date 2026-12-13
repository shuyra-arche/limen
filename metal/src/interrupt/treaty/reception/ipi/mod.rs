//! Local software interrupt reception and retained wake observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Scope,
    Busy,
    Unconfirmed,
    Firmware(isize),
}

#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
mod receiver;
#[cfg(all(
    target_arch = "riscv64",
    any(limen_image = "elf", limen_image = "pecoff")
))]
pub use receiver::{Receiver, Wake};
