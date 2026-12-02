//! The original association and exact CPU tree handoff for a Context.
use super::custody::{self, Custody, ProcessorMaterial, ProcessorTransfer};
use super::{CellPage, ContextId, CpuWorker, Error, Nest, Phase};
use crate::metal::memory::mmu::{internal::QualifiedRoot, treaty::Context};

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

pub(crate) enum CpuGate {
    DrainProjection(super::super::ProjectionId),
    Open,
    Retained,
    Closed,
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

pub(crate) struct CpuAssociation {
    nest: &'static Nest,
    id: ContextId,
    processor: usize,
    source: super::association::SourceUse,
}

impl CpuAssociation {
    pub(crate) fn context(&self) -> ContextId {
        self.id
    }

    pub(crate) fn binding(&self) -> super::super::ContextRef {
        super::super::ContextRef::candidate(self.nest, self.id)
    }

    pub(crate) fn claim(
        nest: &'static Nest,
        id: ContextId,
        processor: usize,
        receive: impl FnOnce(Self, QualifiedRoot<CellPage>),
    ) -> Result<(), Error> {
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
            receive(
                Self {
                    nest,
                    id,
                    processor,
                    source,
                },
                tree,
            );
            state.context_record(id).expect("original Context").cpu =
                Some(ProcessorState::Starting(processor));
            state.attach_association(slot, source.id, None);
            Ok(())
        })?
    }

    pub(crate) fn observe<R>(&self, native: impl FnOnce() -> R) -> Result<(Phase, R), Error> {
        self.nest.state.acquire(|state| {
            let record = state.context_record(self.id)?;
            if record.material().is_none()
                || record
                    .cpu
                    .as_ref()
                    .and_then(ProcessorState::resident_processor)
                    != Some(self.processor)
            {
                return Err(Error::Scope);
            }
            Ok((record.view.phase, native()))
        })?
    }

    pub(crate) fn return_tree(
        &self,
        tree: impl FnOnce() -> QualifiedRoot<CellPage>,
    ) -> Result<(), Error> {
        let id = self.id;
        self.nest.state.acquire(|state| {
            let record = state.context_record(id)?;
            assert_eq!(
                record
                    .cpu
                    .as_ref()
                    .and_then(ProcessorState::resident_processor),
                Some(self.processor)
            );
            let position = record.material().ok_or(Error::Scope)?;
            let association = state.association_position(self.source.id)?;
            let tree = tree();
            let binding = super::super::NestLocator::new(self.nest, id.nest());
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
            state.context_record(id).expect("original Context").cpu =
                Some(ProcessorState::Returned);
            state.detach_association(association, self.source.id);
            self.source.release();
            Ok::<_, Error>(())
        })?
    }

    /// Check the complete admission gate and publish the discovered use under
    /// the same Nest Turn. Close can always see an earlier incomplete claim.
    pub(crate) fn gate(
        &self,
        installed: Option<Context>,
        editing: Option<super::super::ProjectionId>,
    ) -> Result<CpuGate, Error> {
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
                return Ok(CpuGate::Open);
            }
            if installed.is_some() && record.units != 0 {
                // Already accepted Units still own their execution environment
                // through the joint original Ended commit.
                return Ok(CpuGate::Retained);
            }
            if let Some(id) = editing.or(record.projection) {
                state.remove_cpu_projection(id)?;
                return Ok(CpuGate::DrainProjection(id));
            }
            record.cpu = Some(ProcessorState::Withdrawing(self.processor));
            let slot = state.association_position(self.source.id)?;
            state.close_association(slot);
            Ok(CpuGate::Closed)
        })?
    }
}
