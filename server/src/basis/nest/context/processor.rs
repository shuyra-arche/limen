//! An additional Context's exclusive use on one original processor.
use core::cell::RefCell;

use super::custody::{self, Custody, ProcessorMaterial, ProcessorTransfer};
use super::{CellPage, ContextId, CpuWorker, Error, Nest, Phase, TurnMode};
use crate::metal::memory::mmu::{
    internal::usage::ProcessorControl,
    treaty::{Context, LocalContext},
};

/// Bounded discovery for the original processor's installation and stop duties.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuUse {
    Offered(usize),
    Starting(usize),
    Installed(usize),
    Withdrawing(usize),
}

pub(super) enum ProcessorState {
    Offered(usize),
    Starting(usize),
    Installed(Context),
    Withdrawing(usize),
    Returned,
}

impl ProcessorState {
    fn resident_processor(&self) -> Option<usize> {
        match self.observation()? {
            CpuUse::Starting(processor)
            | CpuUse::Installed(processor)
            | CpuUse::Withdrawing(processor) => Some(processor),
            CpuUse::Offered(_) => None,
        }
    }

    fn observation(&self) -> Option<CpuUse> {
        Some(match self {
            Self::Offered(cpu) => CpuUse::Offered(*cpu),
            Self::Starting(cpu) => CpuUse::Starting(*cpu),
            Self::Installed(native) => CpuUse::Installed(native.processor()),
            Self::Withdrawing(cpu) => CpuUse::Withdrawing(*cpu),
            Self::Returned => return None,
        })
    }
}

enum Gate {
    DrainProjection(super::super::ProjectionId),
    Open,
    Retained,
    Closed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CpuProgress {
    Pending,
    Installed,
    Returned,
}

impl CpuWorker<'_, '_> {
    /// Offer the exact frozen tree to a single processor under the trusted
    /// Nest owner. An unclaimed offer is recoverable directly by parent close.
    pub fn offer_cpu_context(
        &mut self,
        id: ContextId,
        processor: usize,
        source: &'static super::ProcessorSource,
    ) -> Result<(), Error> {
        let binding = self.locator;
        if id.nest() != binding.id() {
            return Err(Error::Scope);
        }
        let qualification = binding
            .state()
            .acquire(|state| state.cpu_qualification(id))??;
        if !core::ptr::eq(source.qualification(), qualification) {
            return Err(Error::Scope);
        }
        let mut space = super::TurnWorkspace::<3>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.plan(&mut plan)?;
        plan.acquire(super::TurnMode::Fast, |held| {
            let original = source.prepare(held, id)?;
            let state = held.access(binding.state()).expect("original Nest");
            if state.record(binding.id())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let index = &mut state.contexts;
            let key = index.key(id);
            let record = index.records.get_mut(key).ok_or(Error::Gone)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let position = record.material().ok_or(Error::Scope)?;
            let materials = self.context_material.as_mut().expect("published Contexts");
            let slot = custody::original_mut(materials.processors, id, position.index())
                .ok_or(Error::Scope)?;
            let native = &mut slot.as_mut().expect("original processor custody").payload;
            if !matches!(native, ProcessorMaterial::Frozen(_)) {
                return Err(Error::Busy);
            }
            let ProcessorMaterial::Frozen(tree) =
                core::mem::replace(native, ProcessorMaterial::Assigned)
            else {
                unreachable!()
            };
            record.cpu = Some(ProcessorState::Offered(processor));
            assert!(
                index.transfers[position.index()]
                    .replace(Custody::new(
                        binding,
                        id,
                        position,
                        ProcessorTransfer::Offered(tree, original),
                    ))
                    .is_none()
            );
            original.publish(held);
            Ok(())
        })?
    }
}

impl Nest {
    pub fn context_cpu_use(&self, id: ContextId) -> Result<Option<CpuUse>, Error> {
        self.state.acquire(|state| {
            Ok(state
                .context_record(id)?
                .cpu
                .as_ref()
                .and_then(ProcessorState::observation))
        })?
    }
}

type Control = &'static mut LocalContext<'static>;

struct Original {
    nest: &'static Nest,
    id: ContextId,
    processor: usize,
    source: super::association::SourceUse,
}

impl Original {
    /// Check the complete admission gate and publish the discovered use under
    /// the same Nest Turn. Close can always see an earlier incomplete claim.
    fn gate(
        &self,
        installed: Option<Context>,
        editing: Option<super::super::ProjectionId>,
    ) -> Result<Gate, Error> {
        let mut space = super::TurnWorkspace::<2>::new();
        let mut plan = space.plan();
        plan.insert(&self.nest.state).expect("original Nest");
        self.source.source.qualification().plan(&mut plan)?;
        plan.acquire(super::TurnMode::Fast, |held| {
            let open = self.source.source.qualification().is_open(held);
            let state = held.access(&self.nest.state).expect("original Nest");
            let parent = state.record(self.id.nest())?.phase;
            let record = state.context_record(self.id)?;
            if open && parent == Phase::Open && record.view.phase == Phase::Open {
                record.cpu = Some(match installed {
                    Some(context) => ProcessorState::Installed(context),
                    None => ProcessorState::Starting(self.processor),
                });
                return Ok(Gate::Open);
            }
            if installed.is_some() && record.units != 0 {
                // Already accepted Units still own their execution environment
                // through the joint original Ended commit.
                return Ok(Gate::Retained);
            }
            if let Some(id) = editing.or(record.projection) {
                state.remove_cpu_projection(id)?;
                return Ok(Gate::DrainProjection(id));
            }
            record.cpu = Some(ProcessorState::Withdrawing(self.processor));
            let slot = state.association_position(self.source.id)?;
            state.close_association(slot);
            Ok(Gate::Closed)
        })?
    }
}

struct Resident {
    control: ProcessorControl<CellPage>,
    owner: Option<Original>,
    work: super::super::Work,
}

/// Prepaid processor-local storage. The scheduler retains this static slot,
/// including the control during unconfirmed writes, independently of a Unit.
/// RefCell and the native control keep it local to the original processor.
pub struct CpuContextSlot {
    resident: RefCell<Resident>,
}

impl CpuContextSlot {
    pub fn new<const E: usize>(
        control: Control,
        effects: &'static mut super::super::CpuEffects<E>,
    ) -> Self {
        Self::from_control(ProcessorControl::new(control), effects)
    }

    fn from_control<const E: usize>(
        control: ProcessorControl<CellPage>,
        effects: &'static mut super::super::CpuEffects<E>,
    ) -> Self {
        Self {
            resident: RefCell::new(Resident {
                control,
                owner: None,
                work: super::super::Work::new(effects.slots()),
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
        effects: &'static mut super::super::CpuEffects<E>,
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
        let qualification = nest.state.acquire(|state| state.cpu_qualification(id))??;
        let mut space = super::TurnWorkspace::<2>::new();
        let mut plan = space.plan();
        plan.insert(&nest.state).expect("original Nest");
        qualification.plan(&mut plan)?;
        plan.acquire(super::TurnMode::Fast, |held| {
            qualification.check_open(held)?;
            let state = held.access(&nest.state).expect("original Nest");
            if state.record(id.nest())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            state.reap_primary_peers(id.nest())?;
            let slot = state.prepare_association()?;
            let record = state.context_record(id)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if !matches!(&record.cpu, Some(ProcessorState::Offered(cpu)) if *cpu == processor) {
                return Err(Error::Scope);
            }
            let position = record.material().ok_or(Error::Scope)?;
            let transfer = custody::original_mut(state.contexts.transfers, id, position.index())
                .ok_or(Error::State)?;
            let ProcessorTransfer::Offered(tree, source) =
                transfer.take().expect("original processor offer").payload
            else {
                unreachable!("matched original offered CPU")
            };
            local.control.receive(tree);
            local.owner = Some(Original {
                nest,
                id,
                processor,
                source,
            });
            state.context_record(id)?.cpu = Some(ProcessorState::Starting(processor));
            state.attach_association(slot, source.id, None);
            Ok(())
        })?
    }

    pub(crate) fn observe_root(
        &self,
        id: ContextId,
    ) -> Result<(Phase, Option<super::TableId>), Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.id == id)
            .ok_or(Error::Gone)?;
        original.nest.state.acquire(|state| {
            let record = state.context_record(id)?;
            if record.material().is_none()
                || record
                    .cpu
                    .as_ref()
                    .and_then(ProcessorState::resident_processor)
                    != Some(original.processor)
            {
                return Err(Error::Scope);
            }
            Ok((record.view.phase, local.control.root_id()))
        })?
    }

    pub(in crate::basis::nest) fn with_editor<R>(
        &self,
        context: ContextId,
        apply: impl FnOnce(&mut super::super::mapping::Editor<'_, '_, '_>) -> Result<R, Error>,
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
            .filter(|original| original.id == context)
            .ok_or(Error::Gone)?;
        let root = control.installed_mut().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        let binding = super::super::ContextRef::candidate(original.nest, context);
        apply(&mut super::super::mapping::Editor {
            binding,
            root,
            work,
        })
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
        request: super::super::ProjectRequest,
        receiver: &'static crate::basis::cell::AccessPreparation,
        access: crate::basis::cell::AccessId,
        mode: TurnMode,
    ) -> Result<super::super::ProjectionId, Error> {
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
        attempt: super::super::RecoveryAttempt,
        input: super::super::RecoveryInput,
        receiver: &'static crate::basis::cell::AccessPreparation,
        permit: crate::basis::pend::HoldingAccess<super::super::ContextPermit>,
        mode: TurnMode,
    ) -> Result<super::super::ProjectionId, Error> {
        self.with_editor(context, |editor| unsafe {
            editor.publish_recovery(attempt, input, receiver, permit, mode)
        })
    }

    /// Admit one revision selected by the address owner. A fresh full Cell
    /// preparation is required for widening. The Protect operation is checked
    /// at admission; the original Project and Span grants remain continuous.
    pub fn begin_protect(
        &self,
        request: super::super::ProtectRequest,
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
        id: super::super::ProjectionId,
        mode: TurnMode,
    ) -> Result<super::super::ProjectionProgress, Error> {
        self.with_editor(id.context(), |editor| unsafe {
            editor.advance_projection(id, mode)
        })
    }

    pub(crate) fn execution_binding(
        &self,
        id: ContextId,
    ) -> Result<super::super::ContextRef, Error> {
        let local = self.resident.try_borrow().map_err(|_| Error::Busy)?;
        let original = local
            .owner
            .as_ref()
            .filter(|owner| owner.id == id)
            .ok_or(Error::Gone)?;
        let root = local.control.installed().ok_or(Error::State)?;
        root.installed().ok_or(Error::Scope)?;
        Ok(super::super::ContextRef::candidate(original.nest, id))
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
            .filter(|original| original.id == id)
            .ok_or(Error::Gone)?;
        let open = if let Some(root) = control.installed_mut() {
            let (_, current) = root.installed().ok_or(Error::Scope)?;
            let mut editor = super::super::mapping::Editor {
                binding: super::super::ContextRef::candidate(original.nest, id),
                root,
                work,
            };
            if editor.work.prepared.is_some() {
                editor.cancel_preparation(mode)?;
                return Ok(CpuProgress::Pending);
            }
            match original.gate(
                Some(current),
                editor.work.active.as_ref().map(|work| work.id()),
            )? {
                Gate::DrainProjection(projection) => {
                    unsafe { editor.advance_projection(projection, mode) }?;
                    return Ok(CpuProgress::Pending);
                }
                Gate::Open => return Ok(CpuProgress::Installed),
                Gate::Retained => return Ok(CpuProgress::Pending),
                Gate::Closed => false,
            }
        } else {
            matches!(original.gate(None, None)?, Gate::Open)
        };
        if unsafe { control.advance(open, mode) }? {
            original.nest.state.acquire(|state| {
                let record = state.context_record(id)?;
                assert_eq!(
                    record
                        .cpu
                        .as_ref()
                        .and_then(ProcessorState::resident_processor),
                    Some(original.processor)
                );
                let position = record.material().ok_or(Error::Scope)?;
                record.cpu = Some(ProcessorState::Returned);
                let tree = control.take_tree();
                let binding = super::super::NestLocator::new(original.nest, id.nest());
                assert!(
                    state.contexts.transfers[position.index()]
                        .replace(Custody::new(
                            binding,
                            id,
                            position,
                            ProcessorTransfer::Returned(tree),
                        ))
                        .is_none()
                );
                let slot = state
                    .association_position(original.source.id)
                    .expect("original processor association");
                state.detach_association(slot, original.source.id);
                original.source.release();
                Ok::<_, Error>(())
            })??;
            *owner = None;
            return Ok(CpuProgress::Returned);
        }
        Ok(CpuProgress::Pending)
    }
}
