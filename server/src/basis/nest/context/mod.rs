//! Additional logical contexts and the native trees retained on their behalf.

mod authority;
mod processor;
mod requester;
use processor::ProcessorState;
pub use processor::{CpuContextSlot, CpuProgress, CpuUse};
pub use requester::{
    DmaDirection, RequesterAssociation, RequesterControl, RequesterDma, RequesterProgress,
    RequesterSlot,
};
pub(super) mod members;
pub use authority::{ContextPermit, ContextRights};
pub use members::MemberStorage;

use super::{
    CellPage, ContextId, Error, LocalNest, Nest, NestId, Phase, Progress, RequesterSlotId, TableId,
    TurnMode,
};
use crate::basis::pend::{BranchRevoker, DirectSlot, HoldingAccess};
use crate::metal::sync::treaty::TurnWorkspace;
use crate::metal::{
    identity::treaty::{Entry, GenerationTable, Key, ReserveError},
    memory::mmu::{
        external::iommu::table::{FrozenTree, TreeRetirement},
        internal::{RetainedRoot, RootRetirement},
        table::TableProgress,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextObservation {
    pub root: Option<TableId>,
    pub phase: Phase,
}

struct ContextRecord {
    view: ContextObservation,
    cpu: Option<ProcessorState>,
    requester: Option<requester::Member>,
    units: usize,
    projections: usize,
    projection: Option<super::ProjectionId>,
    transfer: Option<RetainedRoot<CellPage>>,
}

pub(super) enum Material {
    Processor,
    Frozen(RetainedRoot<CellPage>),
    Retiring(RootRetirement<CellPage>),
    Device(FrozenTree<CellPage>, Option<super::mapping::DeviceWork>),
    DeviceRetiring(TreeRetirement<CellPage>),
    DeviceBound(
        crate::metal::memory::mmu::external::iommu::table::TreeUse<CellPage>,
        Option<super::mapping::DeviceWork>,
    ),
}

type Materials = &'static mut [Option<Material>];

/// Caller-paid directory positions and independent native return positions.
pub struct ContextStorage<const N: usize> {
    records: [Entry<ContextRecord>; N],
    material: [Option<Material>; N],
}

impl<const N: usize> ContextStorage<N> {
    pub const fn new() -> Self {
        Self {
            records: [const { Entry::EMPTY }; N],
            material: [const { None }; N],
        }
    }
}

impl<const N: usize> Default for ContextStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) struct ContextIndex {
    scope: usize,
    records: GenerationTable<'static, usize, ContextRecord>,
    materials: Option<Materials>,
    live: usize,
    cursor: usize,
}

impl ContextIndex {
    pub(super) fn new<const N: usize>(
        storage: &'static mut ContextStorage<N>,
    ) -> Result<Self, Error> {
        if N == 0 || crate::metal::identity::treaty::Slot::new(N).is_none() {
            return Err(Error::Capacity);
        }
        let scope = core::ptr::from_ref(storage).addr();
        Ok(Self {
            scope,
            records: GenerationTable::new(scope, &mut storage.records)
                .map_err(|_| Error::Capacity)?,
            materials: Some(&mut storage.material),
            live: 0,
            cursor: 0,
        })
    }

    pub(super) fn next_id(&self, nest: NestId) -> Result<ContextId, Error> {
        let key = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(ContextId::at(
            nest,
            Key::new((), key.slot(), key.generation()),
        ))
    }

    pub(super) fn publish(&mut self, id: ContextId, root: Option<TableId>) {
        let key = self.key(id).expect("directory Context");
        let reservation = self.records.reserve().expect("preflighted Context");
        assert_eq!(reservation.key(), key);
        let record = ContextRecord {
            view: ContextObservation {
                root,
                phase: Phase::Open,
            },
            cpu: None,
            requester: None,
            units: 0,
            projection: None,
            projections: 0,
            transfer: None,
        };
        assert!(self.records.publish(reservation, record).is_ok());
        self.live += 1;
    }

    fn settle(&mut self, key: Key<usize>) {
        self.records
            .detach(key)
            .expect("original withdrawn Context");
        let (done, _) = self.records.reclaim(key).expect("detached Context");
        self.records.release(done).expect("original Context slot");
        self.live -= 1;
    }

    pub(super) fn settle_empty(&mut self, id: ContextId) -> Result<(), Error> {
        let key = self.key(id)?;
        let record = self.records.get(key).ok_or(Error::Gone)?;
        if record.view.phase == Phase::Open || record.view.root.is_some() {
            return Err(Error::State);
        }
        self.settle(key);
        Ok(())
    }

    pub(super) fn drain_empty(&mut self) -> bool {
        if self.live == 0 {
            return false;
        }
        let cursor = self.cursor;
        self.cursor = (cursor + 1) % self.records.capacity();
        if let Some((key, record)) = self.records.published_at(cursor) {
            assert!(record.view.root.is_none());
            self.settle(key);
        }
        true
    }

    pub(super) fn take_materials(&mut self) -> Materials {
        self.cursor = 0;
        self.materials.take().expect("unpublished Context storage")
    }

    pub(super) fn return_materials(&mut self, material: Materials) {
        assert_eq!(self.live, 0);
        assert!(self.materials.replace(material).is_none());
    }

    fn key(&self, id: ContextId) -> Result<Key<usize>, Error> {
        let key = id.directory_position().ok_or(Error::Scope)?;
        Ok(Key::new(self.scope, key.slot(), key.generation()))
    }
}

impl super::State {
    fn additional(&mut self, id: ContextId) -> Result<&mut ContextRecord, Error> {
        self.record(id.nest())?;
        let index = self.contexts.as_mut().ok_or(Error::Gone)?;
        let key = index.key(id)?;
        index.records.get_mut(key).ok_or(Error::Gone)
    }

    pub(super) fn additional_phase(&mut self, id: ContextId) -> Result<Phase, Error> {
        Ok(self.additional(id)?.view.phase)
    }

    pub(super) fn active_context(
        &mut self,
        id: ContextId,
    ) -> Result<(Phase, crate::metal::memory::mmu::treaty::Context), Error> {
        if id.is_local() {
            let r = self.record(id.nest())?;
            return Ok((r.phase, r.installed.ok_or(Error::Gone)?.1));
        }
        let r = self.additional(id)?;
        let Some(ProcessorState::Installed(native)) = r.cpu else {
            return Err(Error::Scope);
        };
        Ok((r.view.phase, native))
    }

    pub(super) fn context_unit_count(
        &mut self,
        id: ContextId,
    ) -> Result<Option<&mut usize>, Error> {
        if id.is_local() {
            return Ok(None);
        }
        Ok(Some(&mut self.additional(id)?.units))
    }

    pub(super) fn view_count(&mut self, id: ContextId) -> Result<&mut usize, Error> {
        self.record(id.nest())?;
        if id.is_local() {
            Ok(&mut self.inline_projections)
        } else {
            Ok(&mut self.additional(id)?.projections)
        }
    }

    pub(super) fn context_projection(
        &mut self,
        id: ContextId,
    ) -> Result<Option<super::ProjectionId>, Error> {
        self.record(id.nest())?;
        if id.is_local() {
            Ok(self.local_head)
        } else {
            Ok(self.additional(id)?.projection)
        }
    }

    pub(super) fn context_head(&mut self, id: ContextId) -> &mut Option<super::ProjectionId> {
        if id.is_local() {
            &mut self.local_head
        } else {
            &mut self
                .additional(id)
                .expect("retained original Context")
                .projection
        }
    }

    fn close_context(&mut self, id: ContextId) -> Result<(), Error> {
        let record = self.additional(id)?;
        if record.view.phase == Phase::Open {
            record.view.phase = Phase::Shutting;
        }
        Ok(())
    }
}

impl Nest {
    /// Inspect the one independently funded additional Projection of this
    /// fixed-local CPU Context, including any pending native retirement.
    pub fn context_projection(&self, id: ContextId) -> Result<Option<super::ProjectionId>, Error> {
        self.state.acquire(|state| state.context_projection(id))?
    }

    /// Observe the exact logical Context. An open, unbound root has no installed use.
    pub fn observe_context(&self, id: ContextId) -> Result<ContextObservation, Error> {
        self.state.acquire(|state| {
            let parent = state.record(id.nest())?;
            if id.is_local() {
                return Ok(ContextObservation {
                    root: Some(parent.installed.ok_or(Error::Gone)?.0),
                    phase: parent.phase,
                });
            }
            let index = state.contexts.as_ref().ok_or(Error::Gone)?;
            index
                .records
                .get(index.key(id)?)
                .map(|record| record.view)
                .ok_or(Error::Gone)
        })?
    }
}

impl LocalNest<'_, '_> {
    /// Publish a logical environment with no ordinary projections or processor
    /// associations. The trusted owner supplies a previously withdrawn or
    /// never-installed original tree. Rejection returns that same owner.
    pub fn create_context(
        &mut self,
        root: RetainedRoot<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (RetainedRoot<CellPage>, Error),
    > {
        self.create_managed_context(root, receiver, ContextRights::InspectAndShut, mode)
    }

    /// Publish the original tree and the first management grant together,
    /// explicitly enabling delegation of fixed-local Unit admission.
    pub fn create_bindable_context(
        &mut self,
        root: RetainedRoot<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (RetainedRoot<CellPage>, Error),
    > {
        self.create_managed_context(root, receiver, ContextRights::InspectBindAndShut, mode)
    }

    /// Opt in to independently delegated Unit and ordinary projection admission.
    pub fn create_projectable_context(
        &mut self,
        root: RetainedRoot<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (RetainedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            receiver,
            ContextRights::InspectProjectBindAndShut,
            mode,
        )
    }

    /// Also delegate changes to existing fixed-local projection revisions.
    pub fn create_editable_context(
        &mut self,
        root: RetainedRoot<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (RetainedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            receiver,
            ContextRights::InspectProjectProtectBindAndShut,
            mode,
        )
    }

    /// Issue an explicit initial management grant for this new Context. It
    /// must carry Shut so the recipient can close admission. Narrower
    /// operation holdings can be derived after publication.
    pub fn create_managed_context(
        &mut self,
        root: RetainedRoot<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        rights: ContextRights,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (RetainedRoot<CellPage>, Error),
    > {
        if !rights.covers(ContextRights::Shut) || rights.covers(ContextRights::BindRequester) {
            return Err((root, Error::Scope));
        }
        self.publish_context(root, receiver, rights, mode, |root| {
            (root.id(), Material::Frozen(root))
        })
    }

    /// Publish an initially unbound Sv39 device Context in this Nest. Its
    /// first grant permits inspection and shutdown.
    ///
    /// # Safety
    /// Supply an empty original tree with no reachable device leaves. All
    /// previous walks, bindings, transactions and commands must have settled.
    /// Surrender exclusive installation authority for the tree to this Nest.
    pub unsafe fn create_device_context(
        &mut self,
        root: FrozenTree<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (FrozenTree<CellPage>, Error),
    > {
        self.publish_context(
            root,
            receiver,
            ContextRights::InspectAndShut,
            mode,
            |root| (root.id(), Material::Device(root, None)),
        )
    }

    /// Create an empty device Context and explicitly permit requester admission.
    ///
    /// # Safety
    /// The same exclusive original-tree and settlement requirements apply as
    /// for `create_device_context`.
    pub unsafe fn create_bindable_device_context(
        &mut self,
        root: FrozenTree<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (FrozenTree<CellPage>, Error),
    > {
        self.publish_context(
            root,
            receiver,
            ContextRights::ManageDeviceContext,
            mode,
            |root| (root.id(), Material::Device(root, None)),
        )
    }

    /// Create a device Context with explicit authority to add and remove
    /// ordinary data projections on the idle tree.
    ///
    /// # Safety
    /// Satisfy the same empty-tree, installation and settlement contract as
    /// `create_device_context`. Supply a linked leaf path for each intended IOVA.
    pub unsafe fn create_projectable_device_context(
        &mut self,
        root: FrozenTree<CellPage>,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (FrozenTree<CellPage>, Error),
    > {
        self.publish_context(
            root,
            receiver,
            ContextRights::ManageDeviceProjections,
            mode,
            |root| (root.id(), Material::Device(root, None)),
        )
    }

    fn publish_context<R>(
        &mut self,
        root: R,
        receiver: &'static DirectSlot<ContextPermit>,
        rights: ContextRights,
        mode: TurnMode,
        retain: impl FnOnce(R) -> (TableId, Material),
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), (R, Error)> {
        let binding = self.binding;
        let mut original = Some(root);
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        receiver.plan_publication(&mut plan);
        let result = plan
            .acquire(mode, |held| {
                let state = held.access(binding.state()).expect("original Nest");
                if state.record(binding.id())?.phase != Phase::Open {
                    return Err(Error::Shut);
                }
                let id = state
                    .contexts
                    .as_ref()
                    .ok_or(Error::Capacity)?
                    .next_id(binding.id())?;
                let (holding, revoker) = receiver
                    .publish(held, ContextPermit { id, rights })
                    .map_err(Error::Pend)?;
                let index = held
                    .access(binding.state())
                    .expect("original Nest")
                    .contexts
                    .as_mut()
                    .expect("preflighted directory");
                let (root, material) = retain(original.take().expect("unconsumed Context root"));
                let slot = &mut self
                    .context_material
                    .as_mut()
                    .expect("published Context storage")[id
                    .directory_position()
                    .expect("directory Context")
                    .slot()
                    .index()];
                assert!(slot.replace(material).is_none());
                index.publish(id, Some(root));
                Ok((id, holding, revoker))
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        result.map_err(|e| (original.expect("rejected Context retains original root"), e))
    }

    /// Close the exact additional Context. Closing the primary installation
    /// uses the existing whole-Nest protocol.
    pub fn shut_context(&mut self, id: ContextId) -> Result<(), Error> {
        if id.nest() != self.id() {
            return Err(Error::Scope);
        }
        self.binding
            .state()
            .acquire(|state| state.close_context(id))?
    }

    /// Advance at most one native return operation. The linear material
    /// stays in its caller-paid position across retries and admission checks.
    pub fn advance_context_retirement(
        &mut self,
        id: ContextId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        let binding = self.binding;
        if id.nest() != binding.id() {
            return Err(Error::Scope);
        }
        let step = binding.state().acquire(|state| {
            state.record(id.nest())?;
            let index = state.contexts.as_mut().ok_or(Error::Gone)?;
            let key = index.key(id)?;
            let record = index.records.get_mut(key).ok_or(Error::Gone)?;
            if record.view.phase == Phase::Open {
                return Err(Error::State);
            }
            if record.units != 0 {
                return Ok(Err(Progress::Pending));
            }
            record.view.phase = Phase::Draining;
            if record.view.root.is_none() {
                index.settle(key);
                return Ok(Err(Progress::Retired));
            }
            Ok(Ok(key))
        })??;
        let key = match step {
            Ok(key) => key,
            Err(progress) => return Ok(progress),
        };
        // Material is accessed only through the exclusive LocalNest. No Nest
        // Turn is held while the original table and allocator Turns are acquired.
        let slot = &mut self
            .context_material
            .as_mut()
            .expect("published Context storage")[key.slot().index()];
        match slot.as_mut().expect("retained native Context material") {
            Material::Processor => {
                binding.state().acquire(|state| {
                    let record = state.additional(id)?;
                    // A claimed use stays with the native processor until its
                    // original control has confirmed withdrawal.
                    if matches!(record.cpu, None | Some(ProcessorState::Offered(_))) {
                        let tree = record.transfer.take().expect("original CPU transfer");
                        *slot = Some(Material::Frozen(tree));
                        record.cpu = None;
                    }
                    Ok::<_, Error>(())
                })??;
                return Ok(Progress::Pending);
            }
            Material::Frozen(_) => {
                let Some(Material::Frozen(root)) = slot.take() else {
                    unreachable!()
                };
                match root.begin_retirement(mode) {
                    Ok(retirement) => *slot = Some(Material::Retiring(retirement)),
                    Err((root, e)) => {
                        *slot = Some(Material::Frozen(root));
                        return Err(Error::Table(e));
                    }
                }
                return Ok(Progress::Pending);
            }
            Material::DeviceBound(..) => return Ok(Progress::Pending),
            Material::Device(_, Some(work)) => {
                let projection = work.id;
                self.advance_device_projection(projection, mode)?;
                return Ok(Progress::Pending);
            }
            Material::Device(_, None) => {
                let Some(Material::Device(root, None)) = slot.take() else {
                    unreachable!()
                };
                // The idle tree was either surrendered at creation or returned
                // after its last original binding confirmed withdrawal.
                match unsafe { root.begin_retirement(mode) } {
                    Ok(retirement) => *slot = Some(Material::DeviceRetiring(retirement)),
                    Err((root, error)) => {
                        *slot = Some(Material::Device(root, None));
                        return Err(Error::Table(error));
                    }
                }
                return Ok(Progress::Pending);
            }
            Material::DeviceRetiring(retirement) => {
                if retirement.advance(mode).map_err(Error::Table)? == TableProgress::Pending {
                    return Ok(Progress::Pending);
                }
            }
            Material::Retiring(retirement) => {
                if retirement.advance(mode).map_err(Error::Table)? == TableProgress::Pending {
                    return Ok(Progress::Pending);
                }
            }
        }
        binding.state().acquire(|state| {
            state.record(id.nest())?;
            let index = state.contexts.as_mut().ok_or(Error::Gone)?;
            index.settle(key);
            *slot = None;
            Ok::<_, Error>(Progress::Retired)
        })?
    }

    pub(super) fn drain_contexts(&mut self) -> Result<bool, Error> {
        let binding = self.binding;
        let step = binding.state().acquire(|state| {
            state.record(binding.id())?;
            let Some(index) = state.contexts.as_mut().filter(|index| index.live != 0) else {
                return Ok(None);
            };
            let step = index
                .records
                .published_at(index.cursor)
                .map(|(key, record)| {
                    (
                        ContextId::at(binding.id(), Key::new((), key.slot(), key.generation())),
                        record.view.phase,
                    )
                });
            index.cursor = (index.cursor + 1) % index.records.capacity();
            Ok::<_, Error>(Some(step))
        })??;
        match step {
            None => return Ok(false),
            Some(None) => (),
            Some(Some((id, phase))) => {
                let step = if phase == Phase::Open {
                    self.shut_context(id)
                } else {
                    self.advance_context_retirement(id, TurnMode::Slow)
                        .map(|_| ())
                };
                match step {
                    Ok(()) | Err(Error::Gone) => (),
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(true)
    }
}
