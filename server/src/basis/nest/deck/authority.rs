//! The first management holding and its narrower, revocable descendants.

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());
pub(in crate::basis) struct FoundingSeal(());

use super::{DeckId, DeckObservation, NestStorage, Phase};
use crate::basis::nest::Error;
use crate::basis::pend::Derivation;
use crate::basis::pend::{
    BranchRevoker, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HOLDING_TURNS, HoldingAccess,
    HoldingSlot, PendPool, RecordCursor, RecordDiscovery, RootSupply,
};
use crate::utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

/// One operation on an exact Deck. The grant does not prove that an
/// installed native consumer can perform the operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum DeckOperation {
    Inspect = 1,
    Shut = 2,
    AdmitUnit = 4,
    Project = 8,
    Protect = 16,
    Unproject = 32,
    Associate = 64,
    Recover = 128,
}

/// A set of operations that a Deck permit can actually carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeckRights(u8);

impl DeckRights {
    pub const fn only(operation: DeckOperation) -> Self {
        Self(operation as u8)
    }

    pub const fn new(operations: &[DeckOperation]) -> Option<Self> {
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

    pub const fn contains(self, operation: DeckOperation) -> bool {
        self.0 & (operation as u8) != 0
    }

    pub(crate) const fn covers(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }
}

#[derive(Clone, Copy)]
pub struct DeckPermit {
    pub(crate) id: DeckId,
    pub(crate) rights: DeckRights,
}

/// The original shutdown duty for one Deck generation. It remains usable
/// after the first holding is released or revoked.
pub struct DeckClose(TurnLock<Option<DeckId>>);

impl DeckClose {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn original(&self) -> Result<Option<DeckId>, Error> {
        Ok(self.0.acquire(|original| *original)?)
    }

    pub fn shut(&self, nest: &NestStorage, id: DeckId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |_, state| state.close_deck(id))
    }

    pub fn acknowledge(&self, nest: &NestStorage, id: DeckId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |original, state| match state.deck(id) {
            Ok(_) => Err(Error::Busy),
            Err(Error::Gone) => {
                *original = None;
                Ok(())
            }
            Err(error) => Err(error),
        })
    }

    fn with_original<R>(
        &self,
        nest: &NestStorage,
        id: DeckId,
        mode: TurnMode,
        action: impl FnOnce(&mut Option<DeckId>, &mut super::super::State) -> Result<R, Error>,
    ) -> Result<R, Error> {
        if id.nest().scope != core::ptr::from_ref(nest).addr() {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&nest.state).expect("original Nest");
        plan.insert(&self.0).expect("original Deck close position");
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

impl Default for DeckClose {
    fn default() -> Self {
        Self::new()
    }
}

/// Shared record supply, independent first holding and original shutdown duty.
pub struct DeckPublication {
    supply: RootSupply<DeckPermit>,
    close: &'static DeckClose,
}

impl DeckPublication {
    pub const fn new(supply: RootSupply<DeckPermit>, close: &'static DeckClose) -> Self {
        Self { supply, close }
    }

    pub(crate) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.supply.plan(plan);
        plan.insert(&self.close.0)
            .expect("original Deck close position");
    }

    pub(crate) fn publish(
        self,
        nest: &NestStorage,
        held: &mut TurnAccess<'_>,
        permit: DeckPermit,
    ) -> Result<(HoldingAccess<DeckPermit>, BranchRevoker), Error> {
        self.check_close(held)?;
        let origin = nest.origin_held(held, permit.id.nest())?;
        let close = self.close;
        self.supply
            .issue(held, origin, permit, IssueSeal(()), |held, _| {
                *held.access(&close.0).expect("original Deck close position") = Some(permit.id);
            })
            .map_err(Error::Pend)
    }

    pub(crate) fn publish_first(
        self,
        nest: &'static NestStorage,
        destination: super::super::NestDestination<'_>,
        held: &mut TurnAccess<'_>,
        permit: DeckPermit,
    ) -> Result<
        (
            crate::basis::cage::Published<super::super::NestOwner>,
            HoldingAccess<DeckPermit>,
            BranchRevoker,
        ),
        Error,
    > {
        self.check_close(held)?;
        let close = self.close;
        destination.publish_first(
            nest,
            held,
            permit.id.nest(),
            None,
            self.supply,
            permit,
            FoundingSeal(()),
            |held| {
                *held.access(&close.0).expect("original Deck close position") = Some(permit.id);
            },
        )
    }

    fn check_close(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if held
            .access(&self.close.0)
            .expect("original Deck close position")
            .is_some()
        {
            return Err(Error::Busy);
        }
        Ok(())
    }
}

impl DeckPermit {
    pub(crate) fn fixed_management(id: DeckId) -> Self {
        Self {
            id,
            rights: const {
                DeckRights::new(&[
                    DeckOperation::Inspect,
                    DeckOperation::Shut,
                    DeckOperation::AdmitUnit,
                    DeckOperation::Project,
                    DeckOperation::Protect,
                    DeckOperation::Unproject,
                    DeckOperation::Recover,
                ])
                .expect("valid Deck rights")
            },
        }
    }
    pub(crate) fn empty_management(id: DeckId) -> Self {
        Self {
            id,
            rights: const {
                DeckRights::new(&[DeckOperation::Inspect, DeckOperation::Shut])
                    .expect("valid Deck rights")
            },
        }
    }

    pub(crate) fn admits_recovery(self, deck: DeckId) -> bool {
        self.id == deck && self.rights.contains(DeckOperation::Recover)
    }
    pub(crate) fn admits_project(self, deck: DeckId) -> bool {
        self.id == deck && self.rights.contains(DeckOperation::Project)
    }

    pub(crate) fn admits_protect(self, deck: DeckId) -> bool {
        self.id == deck && self.rights.contains(DeckOperation::Protect)
    }

    pub(crate) fn admits_unproject(self, deck: DeckId) -> bool {
        self.id == deck && self.rights.contains(DeckOperation::Unproject)
    }

    pub(crate) fn admits_unit(self, deck: DeckId) -> bool {
        self.id == deck && self.rights.contains(DeckOperation::AdmitUnit)
    }
}

impl NestStorage {
    /// Observe through the actual original holding and all its ancestors.
    pub fn inspect_deck(
        &self,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<DeckObservation, Error> {
        let mut space = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        permit.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if !grant.rights.contains(DeckOperation::Inspect) {
                return Err(Error::Scope);
            }
            Ok(held
                .access(&self.state)
                .expect("original Nest")
                .deck(grant.id)?
                .observation(grant.id))
        })?
    }

    /// Close admission at the same point as validating the live, exact
    /// management branch. Existing return duties can always be settled by the owner.
    pub fn close_deck_authorized(
        &self,
        permit: HoldingAccess<DeckPermit>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 1 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        permit.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let grant = permit.resolve(held).map_err(Error::Pend)?;
            if !grant.rights.contains(DeckOperation::Shut) {
                return Err(Error::Scope);
            }
            held.access(&self.state)
                .expect("original Nest")
                .close_deck(grant.id)
        })?
    }
}

impl crate::basis::nest::NestLocator<'_> {
    /// Recover records from the original publishing Origin while its logical
    /// Nest still exists. This grants no distribution or Deck authority.
    pub fn discover_deck_root(
        self,
        supply: &'static PendPool<DeckPermit>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<DeckPermit>, Error> {
        let id = self.id();
        let origin = self
            .slot
            .state
            .acquire(|state| state.nest(id).map(|record| record.origin))??;
        supply
            .discover_root(origin, cursor, budget)
            .map_err(Error::Pend)
    }
}

impl crate::basis::nest::NestLocator<'_> {
    /// Derive a restricted grant for the exact managed Deck, including
    /// a fixed path whose actual control is retained by its provider.
    pub fn derive_deck(
        self,
        source: HoldingAccess<DeckPermit>,
        pool: &'static PendPool<DeckPermit>,
        receiver: &'static HoldingSlot<DeckPermit>,
        rights: DeckRights,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<DeckPermit>, BranchRevoker), Error> {
        let nest = self.id();
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state).expect("original Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.id.nest() != nest || !parent.rights.covers(rights) {
                return Err(Error::Scope);
            }
            let state = held.access(&self.slot.state).expect("original Nest");
            if state.nest(nest)?.phase != Phase::Living
                || state.deck(parent.id)?.phase() != Phase::Living
            {
                return Err(Error::Shut);
            }
            let proof = Derivation::new(
                held,
                source,
                DeckPermit { rights, ..parent },
                DeriveSeal(()),
                |_, _| {},
            );
            proof.commit(pool, receiver).map_err(Error::Pend)
        })?
    }
}

use crate::basis::nest::NestManagement;
impl NestStorage {
    /// Publish a logical Deck with its first grant and independent close position.
    pub fn create_empty_deck(
        &self,
        management: HoldingAccess<NestManagement>,
        initial: DeckPublication,
        mode: TurnMode,
    ) -> Result<(DeckId, HoldingAccess<DeckPermit>, BranchRevoker), Error> {
        let mut space = TurnWorkspace::<{ 4 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        management.plan_authority(&mut plan).map_err(Error::Pend)?;
        initial.plan(&mut plan);
        plan.acquire(mode, |held| {
            let nest = management
                .resolve_distribution(held)
                .map_err(Error::Pend)?
                .id();
            let id = held
                .access(&self.state)
                .expect("original Nest")
                .prepare_deck(nest)?;
            let (grant, revoker) = initial.publish(self, held, DeckPermit::empty_management(id))?;
            held.access(&self.state)
                .expect("original Nest")
                .publish_empty_deck(id);
            Ok((id, grant, revoker))
        })?
    }
}
