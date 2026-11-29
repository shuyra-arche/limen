//! AArch64 CPU affinity descriptions, without reading native registers.

use super::super::cpu::{Candidate, Scope};
use crate::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node, NodeId};

pub(in crate::metal) const AFFINITY_MASK: u64 = 0xff00ffffff;
const CPU_LIMIT: usize = 64;

/// A processor described in the original tree. Its processor must still enter
/// and confirm its own affinity before Limen treats it as ready.
#[derive(Clone, Copy, Debug)]
pub struct CpuCandidate<'a> {
    pub source: NodeId<'a>,
    pub affinity: usize,
    pub enabled: bool,
    pub starts_with_psci: bool,
}

/// The validated CPU affinity declarations from one device tree.
pub struct Aarch64Cpus<'a> {
    scope: Scope<'a>,
}

impl<'a> Aarch64Cpus<'a> {
    pub fn read(tree: &DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let Some(scope) =
            Scope::read::<CPU_LIMIT>(tree, |node, entry| candidate(node, entry).map(|_| ()))?
        else {
            return Ok(None);
        };
        Ok(Some(Self { scope }))
    }

    pub fn source(&self) -> NodeId<'a> {
        self.scope.source()
    }

    pub fn cpu(&self, affinity: usize) -> Option<CpuCandidate<'a>> {
        let (node, entry) = self.scope.find(affinity as u64)?;
        Some(candidate(&node, entry).expect("validated Arm CPU candidate"))
    }

    pub fn candidates(&self) -> impl Iterator<Item = CpuCandidate<'a>> + '_ {
        self.scope.nodes().filter_map(|node| {
            let entry = self.scope.candidate(&node)?;
            Some(candidate(&node, entry).expect("validated Arm CPU candidate"))
        })
    }
}

fn candidate<'a>(node: &Node<'_, 'a>, entry: Candidate) -> Result<CpuCandidate<'a>, Error> {
    let affinity = entry.id;
    if affinity & !AFFINITY_MASK != 0 {
        return Err(Error::Range);
    }
    let affinity = usize::try_from(affinity).map_err(|_| Error::Range)?;
    let starts_with_psci = node.property(b"enable-method")? == Some(b"psci\0");
    Ok(CpuCandidate {
        source: node.id(),
        affinity,
        enabled: entry.enabled,
        starts_with_psci,
    })
}
