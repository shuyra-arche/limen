//! Machine translation contracts and descriptor access.

pub mod arm;
pub mod assembly;
pub mod binding;
pub mod descriptor;
pub mod device;
mod format;
pub mod native;
pub mod riscv64;
pub mod x86_64;
pub use format::{TableFormat, TableLayout};

/// Exact leaf access shared by CPU descriptor encoders.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeafAccess {
    ReadOnly,
    ReadWrite,
    ReadExecute,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Privilege {
    Kernel,
    User,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Memory {
    Normal,
    Device,
}

/// A control write can only become uncertain after it was issued.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwitchError {
    Context,
    Scope,
    Current,
    Unconfirmed,
}

pub mod external;
pub mod internal;
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(crate) mod native_ops;
pub mod sv;
pub mod table;
pub mod treaty;
