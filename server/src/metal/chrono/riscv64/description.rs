//! The RISC-V timebase frequency declared for the source CPU scope.

use core::num::NonZeroU32;

use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, NodeId, cell};

/// Counter facts from the original CPU-scope node, independent of CPU enumeration.
#[derive(Clone, Copy)]
pub struct RiscvTimebase<'a> {
    source: NodeId<'a>,
    pub(super) hertz: NonZeroU32,
}

impl<'a> RiscvTimebase<'a> {
    pub fn describe(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let Some(cpus) = tree.find_path(b"/cpus")? else {
            return Ok(None);
        };
        let Some(frequency) = cell(cpus.property(b"timebase-frequency")?)? else {
            return Ok(None);
        };
        let hertz = NonZeroU32::new(frequency).ok_or(Error::Range)?;
        Ok(Some(Self {
            source: cpus.id(),
            hertz,
        }))
    }

    pub fn source(self) -> NodeId<'a> {
        self.source
    }

    pub fn hertz(self) -> u32 {
        self.hertz.get()
    }
}
