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
pub struct Aarch64Cpus<'tree, 'a> {
    tree: &'tree DeviceTree<'a>,
    scope: Scope<'a>,
}

impl<'tree, 'a> Aarch64Cpus<'tree, 'a> {
    pub fn read(tree: &'tree DeviceTree<'a>) -> Result<Option<Self>, Error> {
        let Some(scope) = Scope::read(tree)? else {
            return Ok(None);
        };
        scope.scan::<CPU_LIMIT>(tree, |node, entry| candidate(node, entry).map(|_| ()))?;
        let cpus = Self { tree, scope };
        Ok(Some(cpus))
    }

    fn entries(&self) -> impl Iterator<Item = Result<CpuCandidate<'a>, Error>> + '_ {
        self.tree
            .nodes()
            .filter_map(|node| match self.scope.candidate(&node) {
                Ok(Some(entry)) => Some(candidate(&node, entry)),
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            })
    }

    pub fn candidates(&self) -> impl Iterator<Item = CpuCandidate<'a>> + '_ {
        self.entries()
            .map(|entry| entry.expect("validated Arm CPU candidate"))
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
