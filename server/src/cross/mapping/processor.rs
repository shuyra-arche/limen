//! Processor-local custody of the original installed, withdrawing or returned tree.
use core::cell::RefCell;

use crate::{
    basis::{
        cell::table::CellPage,
        nest::{
            ContextId, ContextPermit, ContextRef, CpuAssociation, CpuEffects, CpuGate, Error, Nest,
            Phase, ProjectRequest, ProjectionId, ProjectionProgress, ProtectRequest,
            RecoveryAttempt, RecoveryInput, Work, mapping::Editor,
        },
    },
    metal::{
        memory::mmu::{internal::usage::ProcessorControl, table::TableId, treaty::LocalContext},
        sync::treaty::TurnMode,
    },
};

type Control = &'static mut LocalContext<'static>;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuProgress {
    Pending,
    Installed,
    Returned,
}

struct Resident {
    control: ProcessorControl<CellPage>,
    owner: Option<CpuAssociation>,
    work: Work,
}

/// Prepaid processor-local storage. The scheduler retains this static slot,
/// including the control during unconfirmed writes, independently of a Unit.
/// RefCell and the native control keep it local to the original processor.
pub struct CpuContextSlot {
    resident: RefCell<Resident>,
}

impl CpuContextSlot {
    pub fn new<const E: usize>(control: Control, effects: &'static mut CpuEffects<E>) -> Self {
        Self::from_control(ProcessorControl::new(control), effects)
    }

    fn from_control<const E: usize>(
        control: ProcessorControl<CellPage>,
        effects: &'static mut CpuEffects<E>,
    ) -> Self {
        Self {
            resident: RefCell::new(Resident {
                control,
                owner: None,
                work: Work::with_effects(effects),
            }),
        }
    }

    /// Keep one supervisor firmware subtree resident during this CPU's use
    /// of an independent owned tree. The target acquires and removes the
    /// loan locally while its successor is inactive.
    ///
    /// # Safety
    /// The pointer names the identity-mapped original CR3 page. Its
    /// selected subtree and effective attributes preserve code, stacks,
    /// exception entries and all working data through every installation.
    /// The platform keeps it stable until the last withdrawal on this slot.
    #[cfg(target_arch = "x86_64")]
    pub unsafe fn with_firmware_branch<const E: usize>(
        control: Control,
        original: core::ptr::NonNull<u64>,
        index: usize,
        effects: &'static mut CpuEffects<E>,
    ) -> Self {
        Self::from_control(
            unsafe { ProcessorControl::with_firmware_branch(control, original, index) },
            effects,
        )
    }

    /// Receive an offered frozen tree into the resident slot. No native write
    /// is attempted here. The caller must own the original processor control.
    pub fn claim(&'static self, nest: &'static Nest, id: ContextId) -> Result<(), Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        if local.owner.is_some() {
            return Err(Error::Busy);
        }
        let current = local.control.idle_context().ok_or(Error::State)?;
        if !current.is_current() {
            return Err(Error::Scope);
        }
        let processor = current.processor();
        CpuAssociation::claim(nest, id, processor, |original, tree| {
            local.control.receive(tree);
            local.owner = Some(original);
        })
    }

    pub(crate) fn observe_root(&self, id: ContextId) -> Result<(Phase, Option<TableId>), Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.context() == id)
            .ok_or(Error::Gone)?;
        original.observe(|| local.control.root_id())
    }

    fn with_editor<R>(
        &self,
        context: ContextId,
        apply: impl FnOnce(&mut Editor<'_, '_, '_>) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Resident {
            owner,
            control,
            work,
            ..
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.context() == context)
            .ok_or(Error::Gone)?;
        let root = control.installed_mut().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        let binding = original.binding();
        apply(&mut Editor::processor(binding, root, work))
    }

    /// Join the primary owner's exact address selection, the Context Project
    /// holding and the Cell access on this processor. Reserved placements
    /// also retain the original Span authorization when one is present.
    ///
    /// # Safety
    /// The caller controls the trusted fixed-local environment. All code,
    /// stacks and handlers remain accessible; the target is ordinary coherent
    /// RAM and no independent user may race this native edit.
    pub unsafe fn project(
        &self,
        request: ProjectRequest,
        receiver: &'static crate::basis::cell::AccessPreparation,
        access: crate::basis::cell::AccessId,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        self.with_editor(request.context(), |editor| unsafe {
            editor.project(request, receiver, access, mode)
        })
    }

    /// Publish a recovery decision using this processor's installed CPU Context.
    ///
    /// # Safety
    /// The original processor and native mapping requirements of [Self::project] apply.
    pub unsafe fn publish_recovery(
        &self,
        context: ContextId,
        attempt: RecoveryAttempt,
        input: RecoveryInput,
        receiver: &'static crate::basis::cell::AccessPreparation,
        permit: crate::basis::pend::HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<ProjectionId, Error> {
        self.with_editor(context, |editor| unsafe {
            editor.publish_recovery(attempt, input, receiver, permit, mode)
        })
    }

    /// Admit one revision selected by the address owner. A fresh full Cell
    /// preparation is required for widening. The Protect operation is checked
    /// at admission; the original Project and Span grants remain continuous.
    pub fn begin_protect(
        &self,
        request: ProtectRequest,
        replacement: Option<(
            &'static crate::basis::cell::AccessPreparation,
            crate::basis::cell::AccessId,
        )>,
        mode: TurnMode,
    ) -> Result<u64, Error> {
        self.with_editor(request.context(), |editor| {
            editor.protect_selected(request, replacement, mode)
        })
    }

    /// Advance this processor's original leaf effect. On withdrawal the
    /// caller has stopped all users of the prior revision on this CPU.
    ///
    /// # Safety
    /// Maintain the same native continuity and stopped-user obligations as
    /// the primary owner's advance_projection.
    pub unsafe fn advance_projection(
        &self,
        id: ProjectionId,
        mode: TurnMode,
    ) -> Result<ProjectionProgress, Error> {
        self.with_editor(id.context(), |editor| unsafe {
            editor.advance_projection(id, mode)
        })
    }

    pub(crate) fn execution_binding(&self, id: ContextId) -> Result<ContextRef, Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.context() == id)
            .ok_or(Error::Gone)?;
        let root = local.control.installed().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        Ok(original.binding())
    }

    /// Drive one local step. Closing either gate returns the original tree
    /// only after any accepted install and subsequent withdrawal are settled.
    ///
    /// # Safety
    /// The trusted scheduler preserves the code, stacks, handlers, live data
    /// and page-table visibility required across both native switches. Only
    /// this processor uses the offered tree, through this resident slot.
    pub unsafe fn advance(
        &'static self,
        id: ContextId,
        mode: TurnMode,
    ) -> Result<CpuProgress, Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        let Resident {
            owner,
            control,
            work,
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.context() == id)
            .ok_or(Error::Gone)?;
        let open = if let Some(root) = control.installed_mut() {
            let (_, current) = root.installed().ok_or(Error::Scope)?;
            let mut editor = Editor::processor(original.binding(), root, work);
            if editor.has_preparation() {
                editor.cancel_preparation(mode)?;
                return Ok(CpuProgress::Pending);
            }
            match original.gate(Some(current), editor.editing_projection())? {
                CpuGate::DrainProjection(projection) => {
                    unsafe { editor.advance_projection(projection, mode) }?;
                    return Ok(CpuProgress::Pending);
                }
                CpuGate::Open => return Ok(CpuProgress::Installed),
                CpuGate::Retained => return Ok(CpuProgress::Pending),
                CpuGate::Closed => false,
            }
        } else {
            matches!(original.gate(None, None)?, CpuGate::Open)
        };
        if unsafe { control.advance(open, mode) }? {
            original.return_tree(|| control.take_tree())?;
            *owner = None;
            return Ok(CpuProgress::Returned);
        }
        Ok(CpuProgress::Pending)
    }
}

#[cfg(target_arch = "riscv64")]
impl CpuContextSlot {
    pub(crate) fn with_fault_usage(
        &self,
        context: ContextId,
        qualify: impl FnOnce(
            ContextRef,
            &crate::metal::memory::mmu::internal::Usage<'_, '_, CellPage>,
        ) -> Result<crate::basis::nest::FaultTarget, Error>,
    ) -> Result<crate::basis::nest::FaultTarget, Error> {
        self.with_editor(context, |editor| editor.with_fault_usage(qualify))
    }
}
