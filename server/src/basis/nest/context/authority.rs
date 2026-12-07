//! The first management holding and its narrower, revocable descendants.

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());

use super::{ContextId, ContextObservation, Nest, Phase};
use crate::basis::nest::Error;
use crate::basis::pend::Derivation;
use crate::basis::pend::{
    BranchRevoker, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess,
    HoldingSlot, PendPool, RecordCursor, RecordDiscovery, RootSupply,
};
use crate::metal::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

/// One operation on an exact Context. The grant does not prove that an
/// installed native consumer can perform the operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ContextOperation {
    Inspect = 1,
    Shut = 2,
    AdmitUnit = 4,
    Project = 8,
    Protect = 16,
    Unproject = 32,
    Associate = 64,
    Recover = 128,
}

/// A set of operations that a Context permit can actually carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextRights(u8);

impl ContextRights {
    pub const fn only(operation: ContextOperation) -> Self {
        Self(operation as u8)
    }

    pub const fn new(operations: &[ContextOperation]) -> Option<Self> {
        let mut bits = 0;
        let mut index = 0;
        while index < operations.len() {
            bits |= operations[index] as u8;
            index += 1;
        }
        match bits {
            1 | 2 | 3 | 4 | 7 | 8 | 15 | 16 | 31 | 32 | 64 | 67 | 107 | 128 | 136 | 191 => {
                Some(Self(bits))
            }
            _ => None,
        }
    }

    pub const fn contains(self, operation: ContextOperation) -> bool {
        self.0 & (operation as u8) != 0
    }

    pub(crate) const fn covers(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
}

#[derive(Clone, Copy)]
pub struct ContextPermit {
    pub(crate) id: ContextId,
    pub(crate) rights: ContextRights,
}

/// The original shutdown duty for one Context generation. It remains usable
/// after the first holding is released or revoked.
pub struct ContextClose(TurnLock<Option<ContextId>>);

impl ContextClose {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn original(&self) -> Result<Option<ContextId>, Error> {
        Ok(self.0.acquire(|original| *original)?)
    }

    pub fn shut(&self, nest: &Nest, id: ContextId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |_, state| state.close_context(id))
    }

    pub fn acknowledge(&self, nest: &Nest, id: ContextId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |original, state| {
            match state.context_record(id) {
                Ok(_) => Err(Error::Busy),
                Err(Error::Gone) => {
                    *original = None;
                    Ok(())
                }
                Err(error) => Err(error),
            }
        })
    }

    fn with_original<R>(
        &self,
        nest: &Nest,
        id: ContextId,
        mode: TurnMode,
        action: impl FnOnce(&mut Option<ContextId>, &mut super::super::State) -> Result<R, Error>,
    ) -> Result<R, Error> {
        if id.nest().scope != core::ptr::from_ref(nest).addr() {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&nest.state).expect("original Nest");
        plan.insert(&self.0)
            .expect("original Context close position");
        plan.acquire(mode, |held| {
            let (original, state) = held
                .access_pair(&self.0, &nest.state)
                .expect("original close position and Nest");
            if *original != Some(id) {
                return Err(Error::Gone);
            }
            action(original, state)
        })?
    }
}

impl Default for ContextClose {
    fn default() -> Self {
        Self::new()
    }
}

/// Shared record supply, independent first holding and original shutdown duty.
pub struct ContextPublication {
    supply: RootSupply<ContextPermit>,
    close: &'static ContextClose,
}

impl ContextPublication {
    pub const fn new(supply: RootSupply<ContextPermit>, close: &'static ContextClose) -> Self {
        Self { supply, close }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.supply.plan(plan);
        plan.insert(&self.close.0)
            .expect("original Context close position");
    }

    pub(crate) fn publish(
        self,
        nest: &Nest,
        held: &mut TurnAccess<'_>,
        permit: ContextPermit,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        self.install(held, permit, |supply, held| {
            let origin = nest.origin_held(held, permit.id.nest())?;
            supply
                .issue(held, origin, permit, IssueSeal(()), |_, _| {})
                .map_err(Error::Pend)
        })
    }

    pub(crate) fn publish_first(
        self,
        nest: &'static Nest,
        destination: super::super::NestDestination<'_>,
        held: &mut TurnAccess<'_>,
        permit: ContextPermit,
    ) -> Result<
        (
            crate::basis::cage::Published<super::super::NestOwner>,
            HoldingAccess<ContextPermit>,
            BranchRevoker,
        ),
        Error,
    > {
        destination.publish_first(nest, held, permit.id.nest(), None, |held, origin| {
            self.install(held, permit, |supply, held| {
                supply.install(held, origin, permit).map_err(Error::Pend)
            })
        })
    }

    fn install(
        self,
        held: &mut TurnAccess<'_>,
        permit: ContextPermit,
        issue: impl FnOnce(
            RootSupply<ContextPermit>,
            &mut TurnAccess<'_>,
        ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error>,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        if held
            .access(&self.close.0)
            .expect("original Context close position")
            .is_some()
        {
            return Err(Error::Busy);
        }
        let grant = issue(self.supply, held)?;
        *held
            .access(&self.close.0)
            .expect("original Context close position") = Some(permit.id);
        Ok(grant)
    }
}

impl ContextPermit {
    pub(crate) fn fixed_management(id: ContextId) -> Self {
        Self {
            id,
            rights: const {
                ContextRights::new(&[
                    ContextOperation::Inspect,
                    ContextOperation::Shut,
                    ContextOperation::AdmitUnit,
                    ContextOperation::Project,
                    ContextOperation::Protect,
                    ContextOperation::Unproject,
                    ContextOperation::Recover,
                ])
                .expect("valid Context rights")
            },
        }
    }
    pub(crate) fn empty_management(id: ContextId) -> Self {
        Self {
            id,
            rights: const {
                ContextRights::new(&[ContextOperation::Inspect, ContextOperation::Shut])
                    .expect("valid Context rights")
            },
        }
    }

    pub(crate) fn admits_recovery(self, context: ContextId) -> bool {
        self.id == context && self.rights.contains(ContextOperation::Recover)
    }
    pub(crate) fn admits_project(self, context: ContextId) -> bool {
        self.id == context && self.rights.contains(ContextOperation::Project)
    }

    pub(crate) fn admits_protect(self, context: ContextId) -> bool {
        self.id == context && self.rights.contains(ContextOperation::Protect)
    }

    pub(crate) fn admits_unproject(self, context: ContextId) -> bool {
        self.id == context && self.rights.contains(ContextOperation::Unproject)
    }

    pub(crate) fn admits_unit(self, context: ContextId) -> bool {
        self.id == context && self.rights.contains(ContextOperation::AdmitUnit)
    }
}

impl Nest {
    /// Recover records from the original publishing Origin while its logical
    /// Nest still exists. This grants no distribution or Context authority.
    pub fn discover_context_root(
        &self,
        id: super::NestId,
        supply: &'static PendPool<ContextPermit>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<ContextPermit>, Error> {
        let origin = self
            .state
            .acquire(|state| state.record(id).map(|record| record.origin))??;
        supply
            .discover_root(origin, cursor, budget)
            .map_err(Error::Pend)
    }

    /// Derive a restricted grant for the exact managed Context, including
    /// a fixed path whose actual control is retained by its provider.
    pub fn derive_context(
        &self,
        nest: super::NestId,
        source: HoldingAccess<ContextPermit>,
        pool: &'static PendPool<ContextPermit>,
        receiver: &'static HoldingSlot<ContextPermit>,
        rights: ContextRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<ContextPermit>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.id.nest() != nest || !parent.rights.covers(rights) {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("original Nest");
            if state.record(nest)?.phase != Phase::Open
                || state.context_phase(parent.id)? != Phase::Open
            {
                return Err(Error::Shut);
            }
            let proof = Derivation::new(
                held,
                source,
                ContextPermit { rights, ..parent },
                DeriveSeal(()),
                |_, _| {},
            );
            proof.commit(pool, receiver).map_err(Error::Pend)
        })?
    }

    /// Observe through the actual original holding and all its ancestors.
    pub fn inspect_context(
        &self,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<ContextObservation, Error> {
        let mut space = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        permit.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if !grant.rights.contains(ContextOperation::Inspect) {
                return Err(Error::Scope);
            }
            Ok(held
                .access(&self.state)
                .expect("original Nest")
                .context_record(grant.id)?
                .observation(grant.id))
        })?
    }

    /// Close admission at the same point as validating the live, exact
    /// management branch. Existing return duties can always be settled by the owner.
    pub fn shut_context_authorized(
        &self,
        permit: HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        permit.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if !grant.rights.contains(ContextOperation::Shut) {
                return Err(Error::Scope);
            }
            held.access(&self.state)
                .expect("original Nest")
                .close_context(grant.id)
        })?
    }
}
