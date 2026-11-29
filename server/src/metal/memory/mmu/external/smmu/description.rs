//! Firmware location and original SMMUv3 capability observations.

use crate::metal::platform::description::devicetree::{Error as TreeError, Node};
use limen_treaty::model::PhysicalRange;

pub fn registers(node: Node<'_, '_>) -> Result<Option<PhysicalRange>, TreeError> {
    if !node.enabled()? || !node.compatible(b"arm,smmu-v3")? {
        return Ok(None);
    }
    if node.property(b"#iommu-cells")? != Some(&1u32.to_be_bytes()) {
        return Err(TreeError::Unsupported);
    }
    Ok(Some(node.register(0)?))
}

#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub stage_two: bool,
    pub granule_4k: bool,
    pub enabled: bool,
    pub(super) aarch64_tables: bool,
}

/// Original ID registers, independent of CR0 acknowledgement and ownership.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Description {
    idr0: u32,
    idr1: u32,
    idr5: u32,
}

impl Description {
    pub const fn describe(idr0: u32, idr1: u32, idr5: u32) -> Self {
        Self { idr0, idr1, idr5 }
    }

    pub const fn source(self) -> [u32; 3] {
        [self.idr0, self.idr1, self.idr5]
    }

    /// Firmware-preset tables are outside the current installation contract.
    pub const fn tables_preset(self) -> bool {
        self.idr1 & (1 << 30) != 0
    }

    pub const fn stream_bits(self) -> u32 {
        self.idr1 & 63
    }

    pub(super) const fn profile(self, enabled: bool) -> Profile {
        Profile {
            stage_two: self.idr0 & 1 != 0,
            granule_4k: self.idr5 & (1 << 4) != 0,
            enabled,
            aarch64_tables: (self.idr0 >> 2) & 2 != 0,
        }
    }
}
