//! AArch64 CPU affinity descriptions, without reading native registers.

use super::super::cpu::{Cpu, Scope};
use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node, NodeId};

pub(in crate::metal) const AFFINITY_MASK: u64 = 0xff00ffffff;
const CPU_LIMIT: usize = 64;

/// The validated CPU affinity declarations from one device tree.
pub struct Aarch64Cpus<'a> {
    scope: Scope<'a>,
}

impl<'a> Aarch64Cpus<'a> {
    pub fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        Ok(Scope::read::<CPU_LIMIT>(tree, validate_affinity)?.map(|scope| Self { scope }))
    }

    pub fn source(&self) -> NodeId<'a> {
        self.scope.source()
    }

    pub fn cpu(&self, affinity: u64) -> Option<Cpu<Node<'_, 'a>>> {
        self.scope.find(affinity)
    }

    pub fn candidates(&self) -> impl Iterator<Item = Cpu<Node<'_, 'a>>> + '_ {
        self.scope.candidates()
    }
}

fn validate_affinity(affinity: u64) -> Result<(), Error> {
    if affinity & !AFFINITY_MASK != 0 {
        return Err(Error::Range);
    }
    usize::try_from(affinity).map_err(|_| Error::Range)?;
    Ok(())
}
