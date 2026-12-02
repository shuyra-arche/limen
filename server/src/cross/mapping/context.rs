//! Observe an exact Context using its original native owner.

use crate::cross::CpuContextSlot;
use crate::{
    basis::nest::{ContextId, CpuWorker, Error, Nest, NestWorker, Phase},
    metal::memory::mmu::table::TableId,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RootObservation {
    pub phase: Phase,
    pub root: Option<TableId>,
}

impl From<(Phase, Option<TableId>)> for RootObservation {
    fn from((phase, root): (Phase, Option<TableId>)) -> Self {
        Self { phase, root }
    }
}

impl Nest {
    /// Observe a Context that has no translation root.
    pub fn observe_rootless(&self, id: ContextId) -> Result<RootObservation, Error> {
        self.observe_rootless_context(id)
            .map(|phase| RootObservation { phase, root: None })
    }
}

impl CpuWorker<'_, '_> {
    /// Observe the root of an exact Context held by this worker.
    pub fn observe_context(&self, id: ContextId) -> Result<RootObservation, Error> {
        let observed = if id == self.context() {
            self.observe_primary_root()
        } else {
            self.observe_resident_root(id)
        };
        observed.map(RootObservation::from)
    }
}

impl NestWorker<'static, 'static, ()> {
    /// Observe the exact native tree in this external worker's custody.
    pub fn observe_context(&self, id: ContextId) -> Result<RootObservation, Error> {
        self.observe_resident_root(id).map(RootObservation::from)
    }
}

impl CpuContextSlot {
    /// Observe the exact tree assigned to this processor's original control.
    pub fn observe_context(&self, id: ContextId) -> Result<RootObservation, Error> {
        self.observe_root(id).map(RootObservation::from)
    }
}
