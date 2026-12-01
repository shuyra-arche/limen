//! The first management holding and its narrower, revocable descendants.

use super::{ContextId, ContextObservation, LocalNest, Nest, Phase, TurnMode};
use crate::basis::nest::Error;
use crate::basis::pend::{BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess};
use crate::metal::sync::treaty::TurnWorkspace;

/// Operations supported by the current Context management receiver.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextRights {
    Inspect,
    Shut,
    InspectAndShut,
    BindUnit,
    InspectBindAndShut,
    Project,
    InspectProjectBindAndShut,
    Protect,
    Unproject,
    InspectProjectProtectBindAndShut,
    /// Inspect, Shut, BindUnit, Project, Protect and Unproject.
    ManageCpuContext,
    BindRequester,
    /// Inspect, Shut and admission of an independently controlled requester.
    ManageDeviceContext,
    /// Inspect, Shut, Project, Unproject and BindRequester on a device Context.
    ManageDeviceProjections,
}

impl ContextRights {
    pub(super) fn covers(self, required: Self) -> bool {
        fn bits(right: ContextRights) -> u8 {
            match right {
                ContextRights::Inspect => 1,
                ContextRights::Shut => 2,
                ContextRights::InspectAndShut => 3,
                ContextRights::BindUnit => 4,
                ContextRights::InspectBindAndShut => 7,
                ContextRights::Project => 8,
                ContextRights::InspectProjectBindAndShut => 15,
                ContextRights::Protect => 16,
                ContextRights::InspectProjectProtectBindAndShut => 31,
                ContextRights::Unproject => 32,
                ContextRights::ManageCpuContext => 63,
                ContextRights::BindRequester => 64,
                ContextRights::ManageDeviceContext => 67,
                ContextRights::ManageDeviceProjections => 107,
            }
        }
        bits(self) & bits(required) == bits(required)
    }
}

#[derive(Clone, Copy)]
pub struct ContextPermit {
    pub(super) id: ContextId,
    pub(super) rights: ContextRights,
}

impl ContextPermit {
    pub(in crate::basis::nest) fn empty_management(id: ContextId) -> Self {
        Self {
            id,
            rights: ContextRights::InspectAndShut,
        }
    }

    pub(in crate::basis::nest) fn admits_project(self, context: ContextId) -> bool {
        self.id == context && self.rights.covers(ContextRights::Project)
    }

    pub(in crate::basis::nest) fn admits_protect(self, context: ContextId) -> bool {
        self.id == context && self.rights.covers(ContextRights::Protect)
    }

    pub(in crate::basis::nest) fn admits_unproject(self, context: ContextId) -> bool {
        self.id == context && self.rights.covers(ContextRights::Unproject)
    }

    pub(crate) fn admits_unit(self, context: ContextId) -> bool {
        self.id == context && self.rights.covers(ContextRights::BindUnit)
    }
}

impl LocalNest<'_, '_> {
    /// Issue only a subset of the exact parent's operations and retain its
    /// full ancestry in Pend. A closed Context cannot issue new grants.
    pub fn derive_context(
        &self,
        source: HoldingAccess<ContextPermit>,
        receiver: &'static DirectSlot<ContextPermit>,
        rights: ContextRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        let binding = self.binding;
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.id.nest() != binding.id() || !parent.rights.covers(rights) {
                return Err(Error::Scope);
            }
            let state = held.access(binding.state()).expect("original Nest");
            if state.record(binding.id())?.phase != Phase::Open
                || state.additional(parent.id)?.view.phase != Phase::Open
            {
                return Err(Error::Shut);
            }
            receiver
                .derive(held, source, ContextPermit { rights, ..parent })
                .map_err(Error::Pend)
        })?
    }
}

impl Nest {
    /// Observe through the actual original holding and all its ancestors.
    pub fn inspect_context(
        &self,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<ContextObservation, Error> {
        let mut space = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if !grant.rights.covers(ContextRights::Inspect) {
                return Err(Error::Scope);
            }
            Ok(held
                .access(&self.state)
                .expect("original Nest")
                .additional(grant.id)?
                .view)
        })?
    }

    /// Close admission at the same point as validating the live, exact
    /// management branch. Existing return duties can always be settled by the owner.
    pub fn shut_context_authorized(
        &self,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ HOLDING_TURNS + 1 }>::new();
        let mut plan = space.plan();
        plan.insert(&self.state).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if !grant.rights.covers(ContextRights::Shut) {
                return Err(Error::Scope);
            }
            held.access(&self.state)
                .expect("original Nest")
                .close_context(grant.id)
        })?
    }
}
