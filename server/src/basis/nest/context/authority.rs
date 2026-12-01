//! The first management holding and its narrower, revocable descendants.

use super::{ContextId, ContextObservation, Nest, NestWorker, Phase, TurnMode};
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
    Recover,
    ProjectAndRecover,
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
                ContextRights::ManageCpuContext => 191,
                ContextRights::Recover => 128,
                ContextRights::ProjectAndRecover => 136,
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
    pub(in crate::basis::nest) fn fixed_management(id: ContextId) -> Self {
        Self {
            id,
            rights: ContextRights::ManageCpuContext,
        }
    }
    pub(in crate::basis::nest) fn empty_management(id: ContextId) -> Self {
        Self {
            id,
            rights: ContextRights::InspectAndShut,
        }
    }

    pub(in crate::basis::nest) fn admits_recovery(self, context: ContextId) -> bool {
        self.id == context && self.rights.covers(ContextRights::Recover)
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

impl<W> NestWorker<'_, '_, W> {
    /// Claim the initial holding for an installed Context whose constructor
    /// published it before a grant receiver was attached. This can succeed once.
    pub fn initial_context_grant(
        &self,
        id: ContextId,
        receiver: &'static DirectSlot<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        if id.nest() != self.id() {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(self.binding.state()).expect("original Nest");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(self.binding.state()).expect("original Nest");
            if state.record(self.id())?.phase != Phase::Open {
                return Err(Error::Shut);
            }
            let c = state.context_record(id)?;
            if c.view.phase != Phase::Open {
                return Err(Error::Shut);
            }
            if !c.initial_grant_due {
                return Err(Error::Busy);
            }
            let grant = receiver
                .publish(
                    held,
                    ContextPermit {
                        id,
                        rights: ContextRights::ManageCpuContext,
                    },
                )
                .map_err(Error::Pend)?;
            held.access(self.binding.state())
                .expect("original Nest")
                .context_record(id)
                .expect("original Context")
                .initial_grant_due = false;
            Ok(grant)
        })?
    }
    /// Issue only a subset of the exact parent's operations and retain its
    /// full ancestry in Pend. A closed Context cannot issue new grants.
    pub fn derive_context(
        &self,
        source: HoldingAccess<ContextPermit>,
        receiver: &'static DirectSlot<ContextPermit>,
        rights: ContextRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        self.binding
            .nest
            .derive_context(self.binding.id(), source, receiver, rights, mode)
    }
}

impl Nest {
    /// Derive a restricted grant for the exact managed Context, including
    /// a rootless Fixed Context with no NestWorker worker.
    pub fn derive_context(
        &self,
        nest: super::NestId,
        source: HoldingAccess<ContextPermit>,
        receiver: &'static DirectSlot<ContextPermit>,
        rights: ContextRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.id.nest() != nest || !parent.rights.covers(rights) {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("original Nest");
            if state.record(nest)?.phase != Phase::Open
                || state.context_record(parent.id)?.view.phase != Phase::Open
            {
                return Err(Error::Shut);
            }
            receiver
                .derive(held, source, ContextPermit { rights, ..parent })
                .map_err(Error::Pend)
        })?
    }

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
                .context_record(grant.id)?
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
