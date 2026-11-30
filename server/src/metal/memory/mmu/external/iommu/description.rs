//! Firmware location and original RISC-V IOMMU capability observations.

use super::{Directory, Error};
use crate::metal::platform::description::devicetree::{Error as TreeError, Node};
use limen_treaty::model::PhysicalRange;

pub fn registers(node: Node<'_, '_>) -> Result<Option<PhysicalRange>, TreeError> {
    if !node.enabled()? || !node.compatible(b"riscv,iommu")? {
        return Ok(None);
    }
    if node.property(b"#iommu-cells")? != Some(&1u32.to_be_bytes()) {
        return Err(TreeError::Unsupported);
    }
    Ok(Some(node.register(0)?))
}

#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub sv39: bool,
    pub sv39x4: bool,
    pub debug_translation: bool,
    pub(super) extended_context: bool,
    pub little_endian_tables: bool,
    pub address_bits: u32,
    pub directory: Directory,
}

/// Capabilities and table byte order of the admitted physical interface.
/// Directory selection is supplied separately from its actual owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Description {
    capabilities: u64,
    control: u32,
}

impl Description {
    pub const fn describe(capabilities: u64, control: u32) -> Result<Self, Error> {
        if !Self::version_supported(capabilities) {
            return Err(Error::Version);
        }
        Ok(Self {
            capabilities,
            control,
        })
    }

    pub(super) const fn version_supported(capabilities: u64) -> bool {
        capabilities as u8 == 0x10
    }

    pub const fn source(self) -> (u64, u32) {
        (self.capabilities, self.control)
    }

    pub const fn address_bits(self) -> u32 {
        ((self.capabilities >> 32) & 0x3f) as u32
    }

    pub const fn debug_translation(self) -> bool {
        self.capabilities & (1 << 31) != 0
    }

    pub(super) const fn profile(self, directory: Directory) -> Profile {
        Profile {
            extended_context: self.capabilities & (1 << 22) != 0,
            debug_translation: self.debug_translation(),
            little_endian_tables: self.control & 1 == 0,
            address_bits: self.address_bits(),
            sv39: self.capabilities & (1 << 9) != 0 && self.control & (1 << 2) == 0,
            sv39x4: self.capabilities & (1 << 17) != 0 && self.control & (1 << 2) == 0,
            directory,
        }
    }
}
