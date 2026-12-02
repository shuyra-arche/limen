//! Adoption of the actual installed native root and its prepaid leaf effects.

use crate::{
    basis::{
        cell::table::CellPage,
        nest::{
            ContextPermit, ContextPublication, CpuEffects, CpuWorker, Error, Nest, NestManagement,
            ProcessorSource, cpu_range,
        },
        pend::{BranchRevoker, HoldingAccess},
    },
    metal::{memory::mmu::internal::Usage, sync::treaty::TurnMode},
};

impl Nest {
    /// Accept an already installed root with its original execution
    /// qualification and publish the first Context grant in the same Turn.
    /// Rejection returns the original Usage intact.
    pub fn publish<'control, 'scope, const E: usize>(
        &'static self,
        root: Usage<'control, 'scope, CellPage>,
        effects: &'static mut CpuEffects<E>,
        source: &'static ProcessorSource,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (
            CpuWorker<'control, 'scope>,
            HoldingAccess<ContextPermit>,
            BranchRevoker,
        ),
        (
            Usage<'control, 'scope, CellPage>,
            &'static mut CpuEffects<E>,
            Error,
        ),
    > {
        if root.has_live_peer() || root.has_translations() || root.has_pending_edit() {
            return Err((root, effects, Error::Busy));
        }
        let Some((_, context)) = root.installed() else {
            return Err((root, effects, Error::State));
        };
        match self.publish_cpu(context, source, initial, mode) {
            Ok(adopted) => Ok(adopted.receive(root, effects)),
            Err(error) => Err((root, effects, error)),
        }
    }

    /// Add a real installed root and its original execution qualification to
    /// the published domain. Existing grants and Contexts retain their generations.
    pub fn attach_local_root<'control, 'scope, const E: usize>(
        &'static self,
        management: HoldingAccess<NestManagement>,
        root: Usage<'control, 'scope, CellPage>,
        effects: &'static mut CpuEffects<E>,
        source: &'static ProcessorSource,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (
            CpuWorker<'control, 'scope>,
            HoldingAccess<ContextPermit>,
            BranchRevoker,
        ),
        (
            Usage<'control, 'scope, CellPage>,
            &'static mut CpuEffects<E>,
            Error,
        ),
    > {
        let Some((_, installed)) = root.installed() else {
            return Err((root, effects, Error::State));
        };
        if root.has_live_peer() || root.has_translations() || root.has_pending_edit() {
            return Err((root, effects, Error::Busy));
        }
        let supports = |range| root.supports_window(cpu_range(range));
        match self.attach_cpu(management, installed, source, initial, supports, mode) {
            Ok(adopted) => Ok(adopted.receive(root, effects)),
            Err(error) => Err((root, effects, error)),
        }
    }
}
