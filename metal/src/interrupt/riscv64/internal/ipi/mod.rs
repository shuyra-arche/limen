//! Local software interrupt reception and retained wake observations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Scope,
    Busy,
    Unconfirmed,
    Firmware(isize),
}

#[cfg(limen_firmware = "sbi")]
mod receiver;
#[cfg(limen_firmware = "sbi")]
pub use receiver::{Receiver, Wake};
