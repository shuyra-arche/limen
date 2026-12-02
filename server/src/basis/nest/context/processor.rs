//! An additional Context's exclusive use on one original processor.
use core::cell::RefCell;

use super::{CellPage, ContextId, Error, Material, Nest, NestWorker, Phase, TurnMode};
use crate::metal::memory::mmu::{
    internal::{RetainedRoot, Usage},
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
    Offered(usize, RetainedRoot<CellPage>),
    Starting(usize),
    Installed(Context),
    Withdrawing(usize),
    Returned(RetainedRoot<CellPage>),
}

impl ProcessorState {
    fn observation(&self) -> Option<CpuUse> {
        Some(match self {
            Self::Offered(cpu, _) => CpuUse::Offered(*cpu),
            Self::Starting(cpu) => CpuUse::Starting(*cpu),
            Self::Installed(native) => CpuUse::Installed(native.processor()),
            Self::Withdrawing(cpu) => CpuUse::Withdrawing(*cpu),
            Self::Returned(_) => return None,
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

impl NestWorker<'_, '_> {
    /// Offer the exact frozen tree to a single processor under the trusted
    /// Nest owner. An unclaimed offer is recoverable directly by parent close.
    pub fn offer_cpu_context(&mut self, id: ContextId, processor: usize) -> Result<(), Error> {
        let binding = self.binding;
        if id.nest() != binding.id() {
            return Err(Error::Scope);
        }
        binding.state().acquire(|state| {
            if state.record(binding.id())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let index = &mut state.contexts;
            let key = index.key(id);
            let record = index.records.get_mut(key).ok_or(Error::Gone)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let slot = &mut self.context_material.as_mut().expect("published Contexts")
                [record.material.ok_or(Error::Scope)?.index()];
            if matches!(slot, Some(Material::Device(..))) {
                return Err(Error::Scope);
            }
            if !matches!(slot, Some(Material::Frozen(_))) {
                return Err(Error::Busy);
            }
            let Some(Material::Frozen(tree)) = slot.replace(Material::Processor) else {
                unreachable!()
            };
            record.cpu = Some(ProcessorState::Offered(processor, tree));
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

type Frozen = RetainedRoot<CellPage>;
type Bound = Usage<'static, 'static, CellPage>;
type Control = &'static mut LocalContext<'static>;

#[derive(Clone, Copy)]
enum Step {
    #[cfg(target_arch = "x86_64")]
    Borrowing,
    Prepared,
    Installing,
    Installed,
    Restoring,
    Restored,
}

struct Original {
    nest: &'static Nest,
    id: ContextId,
    processor: usize,
}

impl Original {
    /// Check the complete admission gate and publish the discovered use under
    /// the same Nest Turn. Close can always see an earlier incomplete claim.
    fn gate(
        &self,
        installed: Option<Context>,
        editing: Option<super::super::ProjectionId>,
    ) -> Result<Gate, Error> {
        self.nest.state.acquire(|state| {
            let parent = state.record(self.id.nest())?.phase;
            let record = state.context_record(self.id)?;
            if parent == Phase::Open && record.view.phase == Phase::Open {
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
            Ok(Gate::Closed)
        })?
    }
}

enum Native {
    Frozen(Frozen),
    Bound(Bound, Step),
    Returning(Frozen),
}

struct Resident {
    control: Option<Control>,
    owner: Option<Original>,
    native: Option<Native>,
    work: super::super::Work,
}

/// Prepaid processor-local storage. The scheduler retains this static slot,
/// including the control during unconfirmed writes, independently of a Unit.
/// RefCell and the native control keep it local to the original processor.
pub struct CpuContextSlot {
    resident: RefCell<Resident>,
    #[cfg(target_arch = "x86_64")]
    firmware_branch: Option<(core::ptr::NonNull<u64>, usize)>,
}

impl CpuContextSlot {
    pub fn new(control: Control) -> Self {
        Self {
            resident: RefCell::new(Resident {
                control: Some(control),
                owner: None,
                native: None,
                work: super::super::Work::new(),
            }),
            #[cfg(target_arch = "x86_64")]
            firmware_branch: None,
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
    pub unsafe fn with_firmware_branch(
        control: Control,
        original: core::ptr::NonNull<u64>,
        index: usize,
    ) -> Self {
        let mut slot = Self::new(control);
        slot.firmware_branch = Some((original, index));
        slot
    }

    /// Receive an offered frozen tree into the resident slot. No native write
    /// is attempted here. The caller must own the original processor control.
    pub fn claim(&'static self, nest: &'static Nest, id: ContextId) -> Result<(), Error> {
        let mut local = self.resident.try_borrow_mut().map_err(|_| Error::Busy)?;
        if local.owner.is_some() {
            return Err(Error::Busy);
        }
        let current = local
            .control
            .as_ref()
            .expect("idle CPU control")
            .current()
            .ok_or(Error::State)?;
        if !current.is_current() {
            return Err(Error::Scope);
        }
        let processor = current.processor();
        nest.state.acquire(|state| {
            if state.record(id.nest())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let record = state.context_record(id)?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if !matches!(&record.cpu, Some(ProcessorState::Offered(cpu, _)) if *cpu == processor) {
                return Err(Error::Scope);
            }
            let Some(ProcessorState::Offered(_, tree)) = record.cpu.take() else {
                unreachable!("checked processor offer")
            };
            local.native = Some(Native::Frozen(tree));
            local.owner = Some(Original {
                nest,
                id,
                processor,
            });
            record.cpu = Some(ProcessorState::Starting(processor));
            Ok(())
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
            native,
            work,
            ..
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.id == context)
            .ok_or(Error::Gone)?;
        let Some(Native::Bound(root, Step::Installed)) = native else {
            return Err(Error::State);
        };
        root.installed().ok_or(Error::Scope)?;
        let binding = super::super::ContextRef {
            nest: original.nest,
            context,
        };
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
        let Some(Native::Bound(root, Step::Installed)) = &local.native else {
            return Err(Error::State);
        };
        root.installed().ok_or(Error::Scope)?;
        Ok(super::super::ContextRef {
            nest: original.nest,
            context: id,
        })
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
            native,
            work,
        } = &mut *local;
        let original = owner
            .as_ref()
            .filter(|original| original.id == id)
            .ok_or(Error::Gone)?;
        if let Some(Native::Bound(root, step)) = native.as_mut()
            && matches!(step, Step::Installed)
        {
            let (_, current) = root.installed().ok_or(Error::Scope)?;
            let mut editor = super::super::mapping::Editor {
                binding: super::super::ContextRef {
                    nest: original.nest,
                    context: id,
                },
                root,
                work,
            };
            if editor.work.prepared.is_some() {
                editor.cancel_preparation(mode)?;
                return Ok(CpuProgress::Pending);
            }
            match original.gate(
                Some(current),
                editor.work.active.as_ref().map(|work| work.id),
            )? {
                Gate::DrainProjection(projection) => {
                    unsafe { editor.advance_projection(projection, mode) }?;
                    return Ok(CpuProgress::Pending);
                }
                Gate::Open => return Ok(CpuProgress::Installed),
                Gate::Retained => return Ok(CpuProgress::Pending),
                Gate::Closed => *step = Step::Restoring,
            }
            return Ok(CpuProgress::Pending);
        }
        unsafe { self.advance_control(owner, native, control, mode) }
    }

    // Tree ownership transitions move the native root by value. Keep those
    // stack frames off the installed processor's projection-drain path.
    #[inline(never)]
    unsafe fn advance_control(
        &self,
        owner: &mut Option<Original>,
        native: &mut Option<Native>,
        control: &mut Option<Control>,
        mode: TurnMode,
    ) -> Result<CpuProgress, Error> {
        let original = owner.as_ref().expect("claimed CPU use");
        let id = original.id;
        match native.as_mut().expect("claimed CPU use") {
            Native::Frozen(_) => {
                let open = matches!(original.gate(None, None)?, Gate::Open);
                let Some(Native::Frozen(tree)) = native.take() else {
                    unreachable!()
                };
                if !open {
                    *native = Some(Native::Returning(tree));
                } else {
                    let cpu = control.take().expect("unbound CPU control");
                    match unsafe { tree.bind_control(cpu, mode) } {
                        Ok(bound) => {
                            let step = Step::Prepared;
                            #[cfg(target_arch = "x86_64")]
                            let step = if self.firmware_branch.is_some() {
                                Step::Borrowing
                            } else {
                                step
                            };
                            *native = Some(Native::Bound(bound, step));
                        }
                        Err((tree, cpu, e)) => {
                            *control = Some(cpu);
                            *native = Some(Native::Frozen(tree));
                            return Err(e.into());
                        }
                    }
                }
            }
            Native::Bound(root, step) => match step {
                #[cfg(target_arch = "x86_64")]
                Step::Borrowing => {
                    if matches!(original.gate(None, None)?, Gate::Open) {
                        let (page, index) = self.firmware_branch.expect("local firmware loan");
                        unsafe { root.borrow_predecessor(page, index, mode) }?;
                        *step = Step::Prepared;
                    } else {
                        *step = Step::Restored;
                    }
                }
                Step::Prepared | Step::Installing => {
                    if matches!(step, Step::Prepared)
                        && !matches!(original.gate(None, None)?, Gate::Open)
                    {
                        *step = Step::Restored;
                    } else {
                        // Publish a durable retry position before the first
                        // possible write. An unconfirmed write must settle
                        // even if the parent closes before a retry.
                        *step = Step::Installing;
                        unsafe { root.install() }.map_err(Error::Switch)?;
                        *step = Step::Installed;
                    }
                }
                Step::Installed => unreachable!("installed use handled separately"),
                Step::Restoring => {
                    unsafe { root.restore() }.map_err(Error::Switch)?;
                    *step = Step::Restored;
                }
                Step::Restored => {
                    #[cfg(target_arch = "x86_64")]
                    if self.firmware_branch.is_some() {
                        root.release_predecessor(mode).map_err(Error::Table)?;
                    }
                    let Some(Native::Bound(bound, _)) = native.take() else {
                        unreachable!()
                    };
                    match bound.detach_control(mode) {
                        Ok((tree, cpu)) => {
                            *control = Some(cpu);
                            *native = Some(Native::Returning(tree));
                        }
                        Err((bound, e)) => {
                            *native = Some(Native::Bound(bound, Step::Restored));
                            return Err(Error::Table(e));
                        }
                    }
                }
            },
            Native::Returning(_) => {
                original.nest.state.acquire(|state| {
                    let record = state.context_record(id)?;
                    let Some(Native::Returning(tree)) = native.take() else {
                        unreachable!()
                    };
                    assert_eq!(Some(tree.id()), record.view.root);
                    record.cpu = Some(ProcessorState::Returned(tree));
                    Ok::<_, Error>(())
                })??;
                *owner = None;
                return Ok(CpuProgress::Returned);
            }
        }
        Ok(CpuProgress::Pending)
    }
}
