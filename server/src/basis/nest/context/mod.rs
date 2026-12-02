//! Generational Contexts and their separately retained native materials.

pub(super) mod association;
mod authority;
mod custody;
use crate::metal::memory::mmu::treaty::device;
pub use association::{AssociationStorage, ProcessorSource};
pub(super) use custody::{Custody, DeviceMaterial};
pub use custody::{DeviceStorage, Materials, ProcessorStorage, ProcessorTransfers};
use custody::{ProcessorMaterial, ProcessorTransfer};
pub use device::RequesterBinding;
pub type DeviceRoot = device::DeviceRoot<CellPage>;
mod processor;
mod requester;
pub use processor::CpuUse;
use processor::ProcessorState;
pub(crate) use processor::{CpuAssociation, CpuGate};
pub use requester::{
    RequesterAssociation, RequesterControl, RequesterMembers, RequesterPairObservation,
    RequesterPeer, RequesterProgress, RequesterSlot,
};
pub(super) mod members;
pub use authority::{
    ContextClose, ContextOperation, ContextPermit, ContextPublication, ContextRights,
};
pub use members::MemberStorage;

use super::{
    CellPage, ContextId, CpuWorker, DirectoryLease, Error, Nest, NestId, NestWorker, Phase,
    Progress, Qualification, RequesterSlotId, TableId, TurnMode,
};
use crate::basis::pend::{BranchRevoker, HoldingAccess};
use crate::metal::sync::treaty::TurnWorkspace;
use crate::metal::{
    identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot},
    memory::mmu::{
        external::table::{DeviceFormat, Root},
        internal::{QualifiedRoot, RootRetirement},
        table::TableProgress,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextObservation {
    pub custody: Option<CustodyPosition>,
    pub phase: Phase,
}

/// The original custody position associated with this exact Context.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CustodyPosition(CustodyKind);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CustodyKind {
    Fixed,
    Primary,
    Resident(Slot),
}

struct ContextRecord {
    view: ContextObservation,
    fixed_source: Option<association::SourceUse>,
    cpu_qualification: Option<&'static Qualification>,
    #[cfg(limen_cooperative)]
    peers: [Option<PeerUse>; 2],
    cpu: Option<ProcessorState>,
    associations: usize,
    association_head: Option<Slot>,
    units: usize,
    projections: usize,
    projection: Option<super::ProjectionId>,
}

#[derive(Clone, Copy)]
struct PeerUse {
    native: &'static crate::metal::memory::mmu::internal::Peer,
    association: super::AssociationId,
}

impl ContextRecord {
    fn material(&self) -> Option<Slot> {
        match self.view.custody {
            Some(CustodyPosition(CustodyKind::Resident(slot))) => Some(slot),
            _ => None,
        }
    }

    fn rootless(&self) -> bool {
        matches!(
            self.view.custody,
            None | Some(CustodyPosition(CustodyKind::Fixed))
        )
    }
}

enum RetiredMaterial {
    Rootless,
    Primary(association::SourceUse),
    Resident(Slot),
}

/// Caller-paid directory positions and independent native return positions.
pub struct ContextStorage<const N: usize> {
    records: [Entry<ContextRecord>; N],
}

impl<const N: usize> ContextStorage<N> {
    pub const fn new() -> Self {
        Self {
            records: [const { Entry::EMPTY }; N],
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
    transfers: &'static mut [Option<Custody<ProcessorTransfer>>],
    live: usize,
    cursor: usize,
}

impl ContextIndex {
    pub(super) fn new<const N: usize, const T: usize>(
        storage: &'static mut ContextStorage<N>,
        transfers: &'static mut ProcessorTransfers<T>,
    ) -> Result<Self, Error> {
        let scope = core::ptr::from_ref(storage).addr();
        Ok(Self {
            scope,
            records: GenerationTable::new(scope, &mut storage.records)
                .map_err(|_| Error::Capacity)?,
            transfers: &mut transfers.0,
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

    fn publish(&mut self, id: ContextId, custody: Option<CustodyPosition>) {
        let key = self.key(id);
        let reservation = self.records.reserve().expect("preflighted Context");
        assert_eq!(reservation.key(), key);
        let record = ContextRecord {
            view: ContextObservation {
                custody,
                phase: Phase::Open,
            },
            cpu: None,
            cpu_qualification: None,
            fixed_source: None,
            #[cfg(limen_cooperative)]
            peers: [None; 2],
            associations: 0,
            association_head: None,
            units: 0,
            projection: None,
            projections: 0,
        };
        assert!(self.records.publish(reservation, record).is_ok());
        self.live += 1;
    }

    pub(super) fn publish_empty(&mut self, id: ContextId) {
        self.publish(id, None);
    }

    fn settle(&mut self, key: Key<usize>) {
        self.records
            .detach(key)
            .expect("original withdrawn Context");
        let (done, _) = self.records.reclaim(key).expect("detached Context");
        self.records.release(done).expect("original Context slot");
        self.live -= 1;
    }

    pub(super) fn check_transfer_capacity(&self, processors: usize) -> Result<(), Error> {
        if self.transfers.len() != processors {
            return Err(Error::Capacity);
        }
        if self.transfers.iter().any(Option::is_some) {
            return Err(Error::Busy);
        }
        Ok(())
    }

    pub(super) fn begin_worker(&mut self) {
        self.cursor = 0;
    }

    pub(super) fn is_empty(&self) -> bool {
        self.live == 0 && self.transfers.iter().all(Option::is_none)
    }

    fn key(&self, id: ContextId) -> Key<usize> {
        let key = id.directory_position();
        Key::new(self.scope, key.slot(), key.generation())
    }
}

impl super::NestLocator {
    pub(crate) fn has_context_units(self, id: ContextId) -> Result<bool, Error> {
        self.state().acquire(|state| state.context_has_units(id))?
    }

    pub(super) fn material_position(self, id: ContextId) -> Result<usize, Error> {
        self.state().acquire(|state| {
            state
                .context_record(id)?
                .material()
                .map(Slot::index)
                .ok_or(Error::Scope)
        })?
    }
}

impl super::State {
    fn context_record(&mut self, id: ContextId) -> Result<&mut ContextRecord, Error> {
        self.record(id.nest())?;
        let key = self.contexts.key(id);
        self.contexts.records.get_mut(key).ok_or(Error::Gone)
    }

    pub(super) fn cpu_qualification(
        &mut self,
        id: ContextId,
    ) -> Result<&'static Qualification, Error> {
        self.context_record(id)?
            .cpu_qualification
            .ok_or(Error::Scope)
    }

    pub(super) fn bind_fixed_processor(
        &mut self,
        id: ContextId,
        native: crate::metal::memory::mmu::treaty::Context,
        slot: Slot,
        original: association::SourceUse,
    ) {
        self.attach_association(slot, original.id, None);
        let record = self.context_record(id).expect("new fixed Context");
        record.cpu = Some(ProcessorState::Installed(native));
        record.fixed_source = Some(original);
        record.cpu_qualification = Some(original.source.qualification());
        record.view.custody = Some(CustodyPosition(CustodyKind::Fixed));
        self.record(id.nest()).expect("original Nest").custody = DirectoryLease::Fixed(id);
    }

    pub(crate) fn fixed_processor(
        &mut self,
        id: ContextId,
    ) -> Result<crate::metal::memory::mmu::treaty::Context, Error> {
        let record = self.record(id.nest())?;
        if record.custody != DirectoryLease::Fixed(id) {
            return Err(Error::Scope);
        }
        Ok(self.active_context(id)?.1)
    }

    /// Identify the original resident source of the unchanged physical path.
    pub(crate) fn fixed_source(&mut self, id: ContextId) -> Result<RequesterSlotId, Error> {
        self.context_record(id)?
            .fixed_source
            .map(|source| source.id.source())
            .ok_or(Error::Scope)
    }

    pub(crate) fn context_has_units(&mut self, id: ContextId) -> Result<bool, Error> {
        Ok(*self.context_unit_count(id)? != 0)
    }

    pub(super) fn context_phase(&mut self, id: ContextId) -> Result<Phase, Error> {
        Ok(self.context_record(id)?.view.phase)
    }
    pub(super) fn active_context(
        &mut self,
        id: ContextId,
    ) -> Result<(Phase, crate::metal::memory::mmu::treaty::Context), Error> {
        let r = self.context_record(id)?;
        let Some(ProcessorState::Installed(native)) = r.cpu else {
            return Err(Error::Scope);
        };
        Ok((r.view.phase, native))
    }

    pub(super) fn execution_context(
        &mut self,
        id: ContextId,
        _admitting: bool,
    ) -> Result<(Phase, crate::metal::memory::mmu::treaty::Context), Error> {
        let original = self.active_context(id)?;
        let nest = self.record(id.nest())?;
        if nest.custody == DirectoryLease::Fixed(id) {
            if nest.phase != Phase::Open || original.0 != Phase::Open {
                return Err(Error::Shut);
            }
            self.check_shared_dispatch(id)?;
        }
        let peers = self.context_record(id)?.peers;
        if peers.iter().flatten().any(|peer| !peer.native.returned()) {
            self.check_shared_dispatch(id)?;
            if let Some((peer, native)) = peers.iter().flatten().find_map(|peer| {
                peer.native
                    .native_here()
                    .map(|native| (peer.native, native))
            }) {
                if _admitting && peer.closing() {
                    return Err(Error::Shut);
                }
                return Ok((original.0, native));
            }
        }
        Ok(original)
    }

    pub(super) fn context_unit_count(&mut self, id: ContextId) -> Result<&mut usize, Error> {
        Ok(&mut self.context_record(id)?.units)
    }
    pub(super) fn projection_count(&mut self, id: ContextId) -> Result<&mut usize, Error> {
        Ok(&mut self.context_record(id)?.projections)
    }
    pub(super) fn context_projection(
        &mut self,
        id: ContextId,
    ) -> Result<Option<super::ProjectionId>, Error> {
        Ok(self.context_record(id)?.projection)
    }
    pub(super) fn context_head(&mut self, id: ContextId) -> &mut Option<super::ProjectionId> {
        &mut self
            .context_record(id)
            .expect("retained Context")
            .projection
    }
    pub(super) fn attach_installed(
        &mut self,
        id: ContextId,
        installed: crate::metal::memory::mmu::treaty::Context,
        qualification: &'static Qualification,
        slot: Slot,
        association: super::AssociationId,
    ) {
        self.contexts
            .publish(id, Some(CustodyPosition(CustodyKind::Primary)));
        self.attach_association(slot, association, None);
        let c = self.context_record(id).expect("original Context");
        c.cpu = Some(ProcessorState::Installed(installed));
        c.cpu_qualification = Some(qualification);
        let r = self.record(id.nest()).expect("original Nest");
        r.custody = DirectoryLease::Held(Some(id));
    }
    pub(super) fn retire_installed(
        &mut self,
        id: ContextId,
        source: association::SourceUse,
    ) -> Result<(), Error> {
        self.settle_context(id, RetiredMaterial::Primary(source))
    }
    pub(super) fn reap_primary_peers(&mut self, nest: NestId) -> Result<(), Error> {
        let Some(context) = self.record(nest)?.custody.installed() else {
            return Ok(());
        };
        self.reap_returned_peers(context)
    }

    fn reap_returned_peers(&mut self, context: ContextId) -> Result<(), Error> {
        let peers = self.context_record(context)?.peers;
        for (index, peer) in peers.into_iter().enumerate() {
            if let Some(peer) = peer
                && peer.native.returned()
            {
                let slot = self.association_position(peer.association)?;
                self.detach_association(slot, peer.association);
                self.context_record(context)?.peers[index] = None;
            }
        }
        Ok(())
    }

    // The current shared-root provider has its primary and at most two
    // peers. These edges use its private construction authority, not a
    // separate continuous Associate grant. Reject other provider edges.
    fn shared_associations(
        &mut self,
        context: ContextId,
        qualification: &'static Qualification,
    ) -> Result<[Option<(super::AssociationId, association::Stage)>; 3], Error> {
        let count = self.context_record(context)?.associations;
        let mut snapshot = [None; 3];
        let mut entries = self.context_associations(context)?;
        for entry in &mut snapshot {
            let Some((_, original)) = entries.next() else {
                break;
            };
            if original.id.source().qualification() != qualification.id()
                || original.grant.is_some()
            {
                return Err(Error::Scope);
            }
            *entry = Some((original.id, original.stage));
        }
        if entries.next().is_some() || snapshot.iter().flatten().count() != count {
            return Err(Error::Busy);
        }
        Ok(snapshot)
    }

    pub(super) fn close_shared_hart(&mut self, id: ContextId) -> Result<(), Error> {
        for peer in self.context_record(id)?.peers.iter().flatten() {
            peer.native.close();
        }
        Ok(())
    }

    pub(super) fn close_context(&mut self, id: ContextId) -> Result<(), Error> {
        self.close_shared_hart(id)?;
        self.close_context_associations(id)?;
        let record = self.context_record(id)?;
        if record.view.phase == Phase::Open {
            record.view.phase = Phase::Shutting;
        }
        Ok(())
    }

    pub(super) fn settle_rootless_context(&mut self, id: ContextId) -> Result<(), Error> {
        self.settle_context(id, RetiredMaterial::Rootless)
    }

    /// The native owner reaches this gate only after its original material
    /// returns. Check the remaining logical obligations and custody together.
    fn settle_context(&mut self, id: ContextId, returned: RetiredMaterial) -> Result<(), Error> {
        self.reap_returned_peers(id)?;
        let custody = self.record(id.nest())?.custody;
        let record = self.context_record(id)?;
        let source = match returned {
            RetiredMaterial::Primary(source) => Some(source),
            RetiredMaterial::Rootless => record.fixed_source,
            RetiredMaterial::Resident(_) => None,
        };
        if record.view.phase == Phase::Open {
            return Err(Error::State);
        }
        if record.units != 0
            || record.projections != 0
            || record.projection.is_some()
            || record.associations != usize::from(source.is_some())
            || record
                .peers
                .iter()
                .flatten()
                .any(|peer| !peer.native.returned())
        {
            return Err(Error::Busy);
        }
        let next_custody = match returned {
            RetiredMaterial::Rootless => {
                if !record.rootless() {
                    return Err(Error::State);
                }
                if record.peers.iter().any(Option::is_some) {
                    return Err(Error::Busy);
                }
                let fixed = custody == DirectoryLease::Fixed(id);
                match (fixed, &record.cpu) {
                    (false, None) => {}
                    (true, Some(ProcessorState::Installed(native))) if native.root().is_none() => {}
                    _ => return Err(Error::Busy),
                }
                if self.has_context_exclusions(id) {
                    return Err(Error::Busy);
                }
                fixed.then_some(DirectoryLease::Available)
            }
            RetiredMaterial::Primary(_) => {
                if custody != DirectoryLease::Held(Some(id)) {
                    return Err(Error::Gone);
                }
                if record.view.custody != Some(CustodyPosition(CustodyKind::Primary))
                    || !matches!(record.cpu, Some(ProcessorState::Installed(_)))
                {
                    return Err(Error::State);
                }
                Some(DirectoryLease::Held(None))
            }
            RetiredMaterial::Resident(position) => {
                if record.material() != Some(position) {
                    return Err(Error::State);
                }
                if record.cpu.is_some() {
                    return Err(Error::Busy);
                }
                // Any remaining range exclusion has its own original Nest
                // position once the projection has been removed.
                None
            }
        };
        if let Some(source) = source {
            let slot = self.association_position(source.id)?;
            self.detach_association(slot, source.id);
            source.release();
        }
        self.contexts.settle(self.contexts.key(id));
        if let Some(next) = next_custody {
            self.record(id.nest()).expect("original Nest").custody = next;
        }
        Ok(())
    }

    /// Visit at most one prepaid Context position for the closing Nest.
    pub(super) fn drain_rootless_context(&mut self, nest: NestId) -> Result<bool, Error> {
        let index = &mut self.contexts;
        if index.live == 0 {
            return Ok(false);
        }
        let cursor = index.cursor;
        index.cursor = (cursor + 1) % index.records.capacity();
        if let Some((key, _)) = index.records.published_at(cursor) {
            let id = ContextId::at(nest, Key::new((), key.slot(), key.generation()));
            self.close_context(id)?;
            match self.settle_rootless_context(id) {
                Ok(()) | Err(Error::Busy) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(true)
    }
}

impl Nest {
    /// Return the head of this Context’s retained Projection list.
    pub fn context_projection(&self, id: ContextId) -> Result<Option<super::ProjectionId>, Error> {
        self.next_context_projection(id, None)
    }

    /// Follow one retained Projection in this Context. Restart at the head if
    /// the exact cursor has retired.
    pub fn next_context_projection(
        &self,
        id: ContextId,
        after: Option<super::ProjectionId>,
    ) -> Result<Option<super::ProjectionId>, Error> {
        self.state.acquire(|state| {
            let head = state.context_projection(id)?;
            let Some(cursor) = after else { return Ok(head) };
            if cursor.context() != id {
                return Err(Error::Scope);
            }
            state.next_context_projection_link(cursor)
        })?
    }

    /// Observe the exact logical Context and its opaque custody position.
    pub fn observe_context(&self, id: ContextId) -> Result<ContextObservation, Error> {
        self.state
            .acquire(|state| Ok(state.context_record(id)?.view))?
    }

    pub(crate) fn observe_rootless_context(&self, id: ContextId) -> Result<Phase, Error> {
        self.state.acquire(|state| {
            let ContextObservation { phase, custody } = state.context_record(id)?.view;
            match custody {
                None => Ok(phase),
                Some(CustodyPosition(CustodyKind::Fixed))
                    if state.fixed_processor(id)?.root().is_none() =>
                {
                    Ok(phase)
                }
                _ => Err(Error::Scope),
            }
        })?
    }
}

impl<W> NestWorker<'_, '_, W> {
    pub(crate) fn observe_resident_root(
        &self,
        id: ContextId,
    ) -> Result<(Phase, Option<TableId>), Error> {
        self.locator.state().acquire(|state| {
            state.record(self.locator.id())?;
            let record = state.context_record(id)?;
            let position = record.material().ok_or(Error::Scope)?;
            let phase = record.view.phase;
            let materials = self.context_material.as_ref().ok_or(Error::State)?;
            let root = if let Some(device) = materials.device(id, position.index()) {
                device.native.root_id()
            } else {
                let processor = custody::original(materials.processors, id, position.index())
                    .ok_or(Error::State)?;
                match processor {
                    ProcessorMaterial::Frozen(root) => Some(root.id()),
                    ProcessorMaterial::Retiring(retirement) => retirement.root_id(),
                    ProcessorMaterial::Assigned => {
                        let transfer =
                            custody::original(state.contexts.transfers, id, position.index())
                                .ok_or(Error::Busy)?;
                        Some(transfer.root().id())
                    }
                }
            };
            Ok((phase, root))
        })?
    }
}

impl CpuWorker<'_, '_> {
    pub(crate) fn observe_primary_root(&self) -> Result<(Phase, Option<TableId>), Error> {
        let id = self.context();
        self.locator.state().acquire(|state| {
            if state.record(id.nest())?.custody != DirectoryLease::Held(Some(id)) {
                return Err(Error::Gone);
            }
            let record = state.context_record(id)?;
            assert_eq!(
                record.view.custody,
                Some(CustodyPosition(CustodyKind::Primary))
            );
            Ok((record.view.phase, self.native.payload.root.root_id()))
        })?
    }
}

impl CpuWorker<'_, '_> {
    /// Publish a logical environment with no ordinary projections or processor
    /// associations. The trusted owner supplies a previously withdrawn or
    /// never-installed original tree. Rejection returns that same owner.
    pub fn create_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                ContextRights::new(&[ContextOperation::Inspect, ContextOperation::Shut])
                    .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Publish the original tree and the first management grant together,
    /// explicitly enabling delegation of fixed-local Unit admission.
    pub fn create_bindable_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                ContextRights::new(&[
                    ContextOperation::Inspect,
                    ContextOperation::Shut,
                    ContextOperation::AdmitUnit,
                ])
                .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Opt in to independently delegated Unit and ordinary projection admission.
    pub fn create_projectable_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                ContextRights::new(&[
                    ContextOperation::Inspect,
                    ContextOperation::Shut,
                    ContextOperation::AdmitUnit,
                    ContextOperation::Project,
                ])
                .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Also delegate changes to existing fixed-local projection revisions.
    pub fn create_editable_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        self.create_managed_context(
            root,
            initial,
            const {
                ContextRights::new(&[
                    ContextOperation::Inspect,
                    ContextOperation::Shut,
                    ContextOperation::AdmitUnit,
                    ContextOperation::Project,
                    ContextOperation::Protect,
                ])
                .expect("valid Context rights")
            },
            mode,
        )
    }

    /// Issue an explicit initial management grant for this new Context. It
    /// must carry Shut so the recipient can close admission. Narrower
    /// operation holdings can be derived after publication.
    pub fn create_managed_context(
        &mut self,
        root: QualifiedRoot<CellPage>,
        initial: ContextPublication,
        rights: ContextRights,
        mode: TurnMode,
    ) -> Result<
        (ContextId, HoldingAccess<ContextPermit>, BranchRevoker),
        (QualifiedRoot<CellPage>, Error),
    > {
        if !rights.contains(ContextOperation::Shut) || rights.contains(ContextOperation::Associate)
        {
            return Err((root, Error::Scope));
        }
        let qualification = self.qualification();
        publish_context(
            self.locator,
            self.context_material
                .as_mut()
                .map(|materials| &mut *materials.processors),
            root,
            initial,
            rights,
            Some(qualification),
            mode,
            ProcessorMaterial::Frozen,
        )
    }
}

impl<W> NestWorker<'_, '_, W> {
    /// Publish an initially unbound native device Context in this Nest. Its
    /// first grant permits inspection and shutdown.
    ///
    /// # Safety
    /// Supply an empty original tree with no reachable device leaves. All
    /// previous walks, bindings, transactions and commands must have settled.
    /// Surrender exclusive installation authority for the tree to this Nest.
    pub unsafe fn create_device_context<F: DeviceFormat>(
        &mut self,
        root: Root<CellPage, F>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
    where
        DeviceRoot: From<Root<CellPage, F>>,
    {
        publish_context(
            self.locator,
            self.context_material
                .as_mut()
                .map(|materials| &mut *materials.devices),
            root,
            initial,
            const {
                ContextRights::new(&[ContextOperation::Inspect, ContextOperation::Shut])
                    .expect("valid Context rights")
            },
            None,
            mode,
            |root| DeviceMaterial::new(root.into()),
        )
    }

    /// Create an empty device Context and explicitly permit requester admission.
    ///
    /// # Safety
    /// The same exclusive original-tree and settlement requirements apply as
    /// for `create_device_context`.
    pub unsafe fn create_bindable_device_context<F: DeviceFormat>(
        &mut self,
        root: Root<CellPage, F>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
    where
        DeviceRoot: From<Root<CellPage, F>>,
    {
        publish_context(
            self.locator,
            self.context_material
                .as_mut()
                .map(|materials| &mut *materials.devices),
            root,
            initial,
            const {
                ContextRights::new(&[
                    ContextOperation::Inspect,
                    ContextOperation::Shut,
                    ContextOperation::Associate,
                ])
                .expect("valid Context rights")
            },
            None,
            mode,
            |root| DeviceMaterial::new(root.into()),
        )
    }

    /// Create a device Context with explicit authority to add and remove
    /// ordinary data projections on the idle tree.
    ///
    /// # Safety
    /// Satisfy the same empty-tree, installation and settlement contract as
    /// `create_device_context`. Supply a linked leaf path for each intended IOVA.
    pub unsafe fn create_projectable_device_context<F: DeviceFormat>(
        &mut self,
        root: Root<CellPage, F>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), (Root<CellPage, F>, Error)>
    where
        DeviceRoot: From<Root<CellPage, F>>,
    {
        publish_context(
            self.locator,
            self.context_material
                .as_mut()
                .map(|materials| &mut *materials.devices),
            root,
            initial,
            const {
                ContextRights::new(&[
                    ContextOperation::Inspect,
                    ContextOperation::Shut,
                    ContextOperation::Project,
                    ContextOperation::Unproject,
                    ContextOperation::Associate,
                ])
                .expect("valid Context rights")
            },
            None,
            mode,
            |root| DeviceMaterial::new(root.into()),
        )
    }
}

fn publish_context<R, P>(
    binding: super::NestLocator,
    slots: Option<&mut [Option<Custody<P>>]>,
    root: R,
    initial: ContextPublication,
    rights: ContextRights,
    qualification: Option<&'static Qualification>,
    mode: TurnMode,
    retain: impl FnOnce(R) -> P,
) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), (R, Error)> {
    let mut original = Some(root);
    let mut workspace = TurnWorkspace::<5>::new();
    let mut plan = workspace.plan();
    plan.insert(binding.state()).expect("original Nest");
    if let Some(qualification) = qualification {
        qualification
            .plan(&mut plan)
            .map_err(|error| (original.take().expect("original root"), error))?;
    }
    initial.plan(&mut plan);
    let result = plan
        .acquire(mode, |held| {
            if let Some(qualification) = qualification {
                qualification.check_open(held)?;
            }
            let state = held.access(binding.state()).expect("original Nest");
            if state.record(binding.id())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let id = state.contexts.next_id(binding.id())?;
            let slots = slots.ok_or(Error::Capacity)?;
            let position = custody::vacant(slots)?;
            let (holding, revoker) = initial.publish(held, ContextPermit { id, rights })?;
            let index = &mut held
                .access(binding.state())
                .expect("original Nest")
                .contexts;
            let material = retain(original.take().expect("unconsumed Context root"));
            assert!(
                slots[position.index()]
                    .replace(Custody::new(binding, id, position, material))
                    .is_none()
            );
            index.publish(id, Some(CustodyPosition(CustodyKind::Resident(position))));
            index
                .records
                .get_mut(index.key(id))
                .expect("original Context")
                .cpu_qualification = qualification;
            Ok((id, holding, revoker))
        })
        .map_err(Error::from)
        .and_then(core::convert::identity);
    result.map_err(|e| (original.expect("rejected Context retains original root"), e))
}

/// The exact shared-root membership observed before an offer is attempted.
#[must_use]
pub struct PreparedSharedOffer<const P: usize, const U: usize> {
    context: ContextId,
    views: super::mapping::ContextViews<P>,
    associations: [Option<(super::AssociationId, association::Stage)>; 3],
    members: (usize, Option<[Option<crate::basis::unit::UnitId>; U]>),
}

impl CpuWorker<'_, '_> {
    /// Capture the retained projection, source and Unit membership for one offer.
    pub fn prepare_shared_offer<const P: usize, const U: usize>(
        &self,
    ) -> Result<PreparedSharedOffer<P, U>, Error> {
        let context = self.context();
        let qualification = self.qualification();
        let views = self.binding().context_views::<P>(qualification)?;
        self.locator.state().acquire(|state| {
            Ok(PreparedSharedOffer {
                context,
                views,
                associations: state.shared_associations(context, qualification)?,
                members: state.shared_members::<U>(context)?,
            })
        })?
    }

    /// Offer the installed tree to an additional CPU. The root retains two secondary positions.
    ///
    /// # Safety
    /// Qualify the peer for all trusted mappings, attributes and code in the
    /// original tree. Preserve every resident CPU working environment. The peer
    /// runs admitted Units only and can fence and stop independently. Quiesce
    /// users across native edits until the original revision commits.
    ///
    /// P and U are the caller's prepaid projection and member bounds.
    /// TURNS must cover the full union of dependencies before any new offer.
    #[cfg(limen_cooperative)]
    pub unsafe fn share_installed_context<const P: usize, const U: usize, const TURNS: usize>(
        &mut self,
        offer: PreparedSharedOffer<P, U>,
        processor: usize,
        slot: &'static mut core::mem::MaybeUninit<crate::metal::memory::mmu::internal::Peer>,
    ) -> Result<&'static crate::metal::memory::mmu::internal::Peer, Error> {
        // One Nest, one qualification, and the existing bounded recovery,
        // Cell and two continuous grant paths per retained projection.
        let needed = P
            .checked_mul(4 + 2 * crate::basis::pend::MAX_DEPTH)
            .and_then(|count| count.checked_add(2))
            .ok_or(Error::Capacity)?;
        if TURNS < needed {
            return Err(Error::Capacity);
        }
        let binding = self.locator;
        let context = self.context();
        let qualification = self.qualification();
        if offer.context != context {
            return Err(Error::Scope);
        }
        let PreparedSharedOffer {
            views,
            associations: original_associations,
            members: original_members,
            ..
        } = offer;
        let mut space = TurnWorkspace::<TURNS>::new();
        let mut plan = space.plan();
        plan.insert(binding.state()).expect("original Nest");
        views.plan(&mut plan)?;
        plan.acquire(TurnMode::Fast, |held| {
            views.validate_shared(self.binding(), held)?;
            let state = held.access(binding.state()).expect("original Nest");
            if state.record(binding.id())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if state.shared_associations(context, qualification)? != original_associations
                || state.shared_members::<U>(context)? != original_members
            {
                return Err(Error::Busy);
            }
            state.reap_returned_peers(self.context())?;
            let association_slot = state.prepare_association()?;
            let record = state.context_record(self.context())?;
            if record.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let (index, peer) = self
                .native
                .payload
                .root
                .share(processor, slot)
                .map_err(Error::Switch)?;
            let id = super::AssociationId {
                context: self.context(),
                source: RequesterSlotId {
                    qualification: qualification.id(),
                    slot: core::num::NonZeroUsize::new(core::ptr::from_ref(peer).addr())
                        .expect("permanent peer slot"),
                },
                generation: crate::metal::identity::treaty::Generation::FIRST,
            };
            let returned = record.peers[index].replace(PeerUse {
                native: peer,
                association: id,
            });
            state.attach_association(association_slot, id, None);
            if let Some(original) = returned {
                // The original peer may return between the reap and the native offer.
                let position = state
                    .association_position(original.association)
                    .expect("original returned peer");
                state.detach_association(position, original.association);
            }
            Ok(peer)
        })?
    }

    /// Advance the exact CPU root held by this original worker independently of
    /// the parent Nest and other Contexts. Return duties remain with this worker.
    ///
    /// # Safety
    /// End all independent platform use before restoring the original control.
    /// Retain the working mappings, native scope and table-return path until completion.
    pub unsafe fn advance_installed_context_retirement(
        &mut self,
        id: ContextId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        if id != self.context() {
            return Err(Error::Scope);
        }
        let (units, view) = self.locator.state().acquire(|state| {
            let c = state.context_record(id)?;
            if c.view.phase == Phase::Open {
                return Err(Error::State);
            }
            if c.units == 0 {
                c.view.phase = Phase::Draining;
            }
            Ok::<_, Error>((c.units, c.projection))
        })??;
        if units != 0 {
            return Ok(Progress::Pending);
        }
        if self.native.payload.root.has_pending_supply() {
            unsafe { self.advance_supply(mode) }?;
            return Ok(Progress::Pending);
        }
        if self.native.payload.root.has_pending_prune() {
            unsafe { self.advance_prune(mode) }?;
            return Ok(Progress::Pending);
        }
        if self.native.payload.work.prepared.is_some() {
            self.cancel_preparation(mode)?;
            return Ok(Progress::Pending);
        }
        if let Some(view) = self
            .native
            .payload
            .work
            .active
            .as_ref()
            .map(|work| work.id())
            .or(view)
        {
            self.locator
                .state()
                .acquire(|state| state.remove_cpu_projection(view))??;
            unsafe { self.advance_projection(view, mode) }?;
            return Ok(Progress::Pending);
        }
        if unsafe { self.native.payload.root.advance_retirement(mode) }? == TableProgress::Pending {
            return Ok(Progress::Pending);
        }
        self.locator
            .state()
            .acquire(|state| state.retire_installed(id, self.native.payload.source))??;
        Ok(Progress::Retired)
    }
}

impl<W> NestWorker<'_, '_, W> {
    /// Close the exact Context independently of its parent and other endpoints.
    pub fn shut_context(&mut self, id: ContextId) -> Result<(), Error> {
        if id.nest() != self.id() {
            return Err(Error::Scope);
        }
        self.locator
            .state()
            .acquire(|state| state.close_context(id))?
    }

    /// The original material stays in its caller-paid position across retries and admission checks.
    pub fn advance_context_retirement(
        &mut self,
        id: ContextId,
        mode: TurnMode,
    ) -> Result<Progress, Error> {
        let binding = self.locator;
        if id.nest() != binding.id() {
            return Err(Error::Scope);
        }
        let step = binding.state().acquire(|state| {
            state.record(id.nest())?;
            let index = &mut state.contexts;
            let key = index.key(id);
            let record = index.records.get_mut(key).ok_or(Error::Gone)?;
            if record.view.phase == Phase::Open {
                return Err(Error::State);
            }
            if record.units != 0 {
                return Ok(Err(Progress::Pending));
            }
            record.view.phase = Phase::Draining;
            if record.rootless() {
                state.settle_rootless_context(id)?;
                return Ok(Err(Progress::Retired));
            }
            Ok(Ok(record.material().ok_or(Error::Busy)?))
        })??;
        let position = match step {
            Ok(position) => position,
            Err(progress) => return Ok(progress),
        };
        let materials = self.context_material.as_mut().ok_or(Error::State)?;
        if let Some(slot) = custody::original_mut(materials.devices, id, position.index()) {
            let device = &mut slot.as_mut().expect("original device custody").payload;
            if device.native.bound().is_some() {
                return Ok(Progress::Pending);
            }
            if let Some(id) = device.effects.only().original() {
                self.advance_device_projection(id, mode)?;
                return Ok(Progress::Pending);
            }
            if unsafe { device.native.retire(mode) }.map_err(Error::Table)?
                == TableProgress::Pending
            {
                return Ok(Progress::Pending);
            }
            return settle_resident(binding, id, position, slot);
        }
        let slot = custody::original_mut(materials.processors, id, position.index())
            .ok_or(Error::State)?;
        let original = slot.as_mut().expect("original CPU custody");
        match &mut original.payload {
            ProcessorMaterial::Assigned => {
                binding.state().acquire(|state| {
                    // A claimed use stays with its original processor until confirmed withdrawal.
                    if let Some(transfer) =
                        custody::original_mut(state.contexts.transfers, id, position.index())
                    {
                        let tree = transfer
                            .take()
                            .expect("original transfer")
                            .payload
                            .into_root();
                        state.context_record(id)?.cpu = None;
                        original.payload = ProcessorMaterial::Frozen(tree);
                    }
                    Ok::<_, Error>(())
                })??;
                return Ok(Progress::Pending);
            }
            ProcessorMaterial::Frozen(_) => {
                let ProcessorMaterial::Frozen(root) =
                    core::mem::replace(&mut original.payload, ProcessorMaterial::Assigned)
                else {
                    unreachable!();
                };
                original.payload = match root.begin_retirement(mode) {
                    Ok(retirement) => ProcessorMaterial::Retiring(retirement),
                    Err((root, error)) => {
                        original.payload = ProcessorMaterial::Frozen(root);
                        return Err(Error::Table(error));
                    }
                };
                return Ok(Progress::Pending);
            }
            ProcessorMaterial::Retiring(retirement) => {
                if retirement.advance(mode).map_err(Error::Table)? == TableProgress::Pending {
                    return Ok(Progress::Pending);
                }
            }
        }
        settle_resident(binding, id, position, slot)
    }

    pub(super) fn drain_contexts(&mut self) -> Result<bool, Error> {
        let binding = self.locator;
        let step = binding.state().acquire(|state| {
            state.record(binding.id())?;
            let owner = state.record(binding.id())?.custody.installed();
            let index = &mut state.contexts;
            if index.live == usize::from(owner.is_some()) {
                return Ok(None);
            }
            // The attached processor worker advances its original material separately.
            // Skip that one occupied position without consuming another worker turn.
            if owner.is_some_and(|id| id.directory_position().slot().index() == index.cursor) {
                index.cursor = (index.cursor + 1) % index.records.capacity();
            }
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

fn settle_resident<P>(
    binding: super::NestLocator,
    id: ContextId,
    position: Slot,
    slot: &mut Option<Custody<P>>,
) -> Result<Progress, Error> {
    binding.state().acquire(|state| {
        match state.settle_context(id, RetiredMaterial::Resident(position)) {
            Ok(()) => {}
            Err(Error::Busy) => return Ok(Progress::Pending),
            Err(error) => return Err(error),
        }
        *slot = None;
        Ok(Progress::Retired)
    })?
}

impl Nest {
    /// Attach an external-only worker to an existing empty Nest. The first
    /// Context contains the original device tree and has no CPU installation.
    ///
    /// # Safety
    /// Surrender the idle, empty tree and its exclusive installation authority
    /// after all previous native commands, walks and accesses have retired.
    pub unsafe fn attach_device_context<F: DeviceFormat>(
        &'static self,
        management: HoldingAccess<super::NestManagement>,
        root: Root<CellPage, F>,
        materials: Materials,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (
            super::NestWorker<'static, 'static, ()>,
            ContextId,
            HoldingAccess<ContextPermit>,
            BranchRevoker,
        ),
        (Root<CellPage, F>, Materials, Error),
    >
    where
        DeviceRoot: From<Root<CellPage, F>>,
    {
        if !materials.is_empty() {
            return Err((root, materials, Error::Busy));
        }
        let mut original = Some(root);
        let mut materials = Some(materials);
        let mut space = TurnWorkspace::<{ 4 + crate::basis::pend::HOLDING_TURNS }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        management
            .plan(&mut plan)
            .map_err(Error::Pend)
            .map_err(|e| (original.take().unwrap(), materials.take().unwrap(), e))?;
        initial.plan(&mut plan);
        let result = plan
            .acquire(mode, |held| {
                let grant = management.resolve(held).map_err(Error::Pend)?;
                let state = held.access(&self.state).expect("original Nest");
                let record = state.record.as_ref().ok_or(Error::Gone)?;
                if !grant.owns(record.id) {
                    return Err(Error::Scope);
                }
                if record.phase != Phase::Open {
                    return Err(Error::Shut);
                }
                if record.custody != DirectoryLease::Available {
                    return Err(Error::Busy);
                }
                let id = state.contexts.next_id(record.id)?;
                let material = materials.as_ref().expect("original native directory");
                state
                    .contexts
                    .check_transfer_capacity(material.processor_capacity())?;
                let position = custody::vacant(&*material.devices)?;
                let (permit, revoker) = initial.publish(
                    held,
                    ContextPermit {
                        id,
                        rights: const {
                            ContextRights::new(&[
                                ContextOperation::Inspect,
                                ContextOperation::Shut,
                                ContextOperation::Project,
                                ContextOperation::Unproject,
                                ContextOperation::Associate,
                            ])
                            .expect("valid Context rights")
                        },
                    },
                )?;
                let state = held.access(&self.state).expect("original Nest");
                let index = &mut state.contexts;
                let tree: DeviceRoot = original.take().expect("original device tree").into();
                index.publish(id, Some(CustodyPosition(CustodyKind::Resident(position))));
                index.begin_worker();
                let material = materials.take().expect("original native directory");
                let locator = super::NestLocator::new(self, id.nest());
                assert!(
                    material.devices[position.index()]
                        .replace(Custody::new(
                            locator,
                            id,
                            position,
                            DeviceMaterial::new(tree)
                        ),)
                        .is_none()
                );
                state.record(id.nest()).expect("original Nest").custody =
                    DirectoryLease::Held(None);
                Ok((
                    NestWorker {
                        context_material: Some(material),
                        locator,
                        native: (),
                        scope: core::marker::PhantomData,
                    },
                    id,
                    permit,
                    revoker,
                ))
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        result.map_err(|e| {
            (
                original.expect("original tree retained on rejection"),
                materials.expect("original directory retained on rejection"),
                e,
            )
        })
    }
}

impl super::NestWorker<'static, 'static, ()> {
    /// Return the original material directory once its device Contexts and
    /// external address duties have all settled. Failure retains the worker.
    pub fn detach_external(mut self) -> Result<Materials, (Self, Error)> {
        let result = self
            .locator
            .state()
            .acquire(|state| {
                let id = self.id();
                let record = state.record(id)?;
                if record.custody != DirectoryLease::Held(None) {
                    return Err(Error::State);
                }
                if record.recoverable_refs != 0
                    || !state.mappings.is_empty()
                    || !state.spans.is_empty()
                    || state.has_exclusions()
                {
                    return Err(Error::Busy);
                }
                if !state.contexts.is_empty()
                    || !self
                        .context_material
                        .as_ref()
                        .expect("original device worker")
                        .is_empty()
                {
                    return Err(Error::Busy);
                }
                let record = state.record(id).expect("original Nest");
                record.custody = DirectoryLease::Available;
                if record.phase == Phase::Shutting {
                    record.phase = Phase::Draining;
                }
                Ok(())
            })
            .map_err(Error::from)
            .and_then(core::convert::identity);
        match result {
            Ok(()) => Ok(self
                .context_material
                .take()
                .expect("original native directory")),
            Err(e) => Err((self, e)),
        }
    }
}
