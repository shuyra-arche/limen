//! Range-scoped reservation authority and exact logical commits.

/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());

use crate::basis::pend::Derivation;
use limen_treaty::model::NestRange;

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

use crate::{
    basis::{
        cage::{Delivery, LocalHandle},
        pend::{
            BranchRevoker, Discovery, HoldingAccess, HoldingSlot, PendPool, PreparedUse,
            RecordCursor, RecordDiscovery, RootSupply, Sweep,
        },
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

use super::{DeckLocator, Error, NestId, SpanId};

/// RESERVE for one address window in one exact Nest.
/// This role grants address reservation only.
#[derive(Clone, Copy)]
pub struct NestReserve {
    nest: NestId,
    window: NestRange,
}

impl NestReserve {
    pub(crate) fn publish(
        binding: DeckLocator,
        held: &mut TurnAccess<'_>,
        supply: RootSupply<Self>,
        window: NestRange,
    ) -> Result<(HoldingAccess<Self>, BranchRevoker), Error> {
        let nest = binding.id();
        let origin = binding.owner().origin_held(held, nest)?;
        supply
            .issue(
                held,
                origin,
                Self { nest, window },
                IssueSeal(()),
                |_, _| {},
            )
            .map_err(Error::Pend)
    }

    pub(crate) fn derive(
        binding: DeckLocator,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Self>,
        pool: &'static PendPool<Self>,
        receiver: &'static HoldingSlot<Self>,
        window: NestRange,
    ) -> Result<(HoldingAccess<Self>, BranchRevoker), Error> {
        let narrowed = Self::narrow_held(binding, held, source, window)?;
        let proof = Derivation::new(held, source, narrowed, DeriveSeal(()), |_, _| {});
        proof.commit(pool, receiver).map_err(Error::Pend)
    }

    pub(crate) fn derive_to_cage(
        binding: DeckLocator,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Self>,
        pool: &'static PendPool<Self>,
        receiver: Delivery,
        window: NestRange,
    ) -> Result<(LocalHandle, BranchRevoker), Error> {
        let narrowed = Self::narrow_held(binding, held, source, window)?;
        let proof = Derivation::new(held, source, narrowed, DeriveSeal(()), |_, _| {});
        receiver.derive(proof, pool).map_err(Error::Cage)
    }

    fn narrow_held(
        binding: DeckLocator,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<Self>,
        window: NestRange,
    ) -> Result<Self, Error> {
        binding.check_open(held)?;
        let parent = source.resolve(held).map_err(Error::Pend)?;
        if !parent.belongs_to(binding.id()) {
            return Err(Error::Scope);
        }
        parent.narrow(window)
    }

    pub(crate) fn belongs_to(self, nest: NestId) -> bool {
        self.nest == nest
    }

    pub(crate) fn narrow(self, window: NestRange) -> Result<Self, Error> {
        if !self.window.covers(window) {
            return Err(Error::Scope);
        }
        Ok(Self { window, ..self })
    }

    pub(super) fn admits(self, nest: NestId, range: NestRange) -> bool {
        self.belongs_to(nest) && self.window.covers(range)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevocationProgress {
    Pending,
    Discovered,
    Settled,
}

impl DeckLocator {
    pub(crate) fn reserve_span_held(
        &self,
        held: &mut TurnAccess<'_>,
        range: NestRange,
        reserve: HoldingAccess<NestReserve>,
    ) -> Result<SpanId, Error> {
        self.reserve_span_with(held, range, reserve, |_, _, _| Ok(()))
            .map(|(id, ())| id)
    }

    /// Commit the span and its owner's additional obligations after all participating
    /// branches have admitted their exact use under this same Turn.
    pub(super) fn reserve_span_with<T>(
        &self,
        held: &mut TurnAccess<'_>,
        range: NestRange,
        reserve: HoldingAccess<NestReserve>,
        publish_source: impl FnOnce(&mut TurnAccess<'_>, SpanId, &PreparedUse) -> Result<T, Error>,
    ) -> Result<(SpanId, T), Error> {
        let binding = *self;
        binding.check_open(held)?;
        let permit = reserve.resolve(held).map_err(Error::Pend)?;
        if !permit.admits(binding.id(), range) {
            return Err(Error::Scope);
        }
        let state = held
            .access(binding.state())
            .expect("original installed Nest");
        state.check_reservation(range)?;
        let (position, id) = state.address.spans.prepare(binding.id(), range)?;
        let registration = reserve
            .prepare_use(held, NestId::use_target::<SpanId>(id.0))
            .map_err(Error::Pend)?;
        let source = publish_source(held, id, &registration)?;
        let registration = registration.publish(held);
        held.access(binding.state())
            .expect("original installed Nest")
            .address
            .spans
            .publish(position, id, range, Some(registration));
        Ok((id, source))
    }
}

impl crate::basis::nest::NestLocator<'_> {
    /// Rediscover a pooled reservation root of this exact Nest publication.
    /// This recovery operation does not require a current native Usage or
    /// reopen the original distribution gate.
    pub fn discover_reserve_root(
        self,
        supply: &'static PendPool<NestReserve>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<NestReserve>, Error> {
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
    /// Hand an exact registered use to its original address owner, including
    /// an owner with only a Fixed Deck and no translated worker.
    pub fn advance_revoke(
        self,
        revocation: &Sweep,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        let id_nest = self.id();
        let use_record = match revocation.discover(mode).map_err(Error::Pend)? {
            Discovery::Progress => return Ok(RevocationProgress::Pending),
            Discovery::Scanned => return Ok(RevocationProgress::Discovered),
            Discovery::Settled => return Ok(RevocationProgress::Settled),
            Discovery::Use(original) => original,
        };
        let mut workspace = TurnWorkspace::<2>::new();
        let mut pins = [const { None }; 1];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state).expect("original Nest");
        use_record.plan_branch(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !use_record.check_handoff(held).map_err(Error::Pend)? {
                return Ok(RevocationProgress::Pending);
            }
            let state = held.access(&self.slot.state).expect("original Nest");
            state.nest(id_nest)?;
            let target = use_record.target();
            if let Some(key) = id_nest.use_identity::<SpanId>(target) {
                let id = SpanId(key);
                if state.address.spans.authorization(id)? == Some(use_record) {
                    state.address.spans.close(id)?;
                } else {
                    state.drain_recovery_source(id, use_record)?;
                }
            } else if let Some(id) = state.view_target(id_nest, target) {
                state.revoke_view(id, use_record)?;
            } else if !state.revoke_recovery(id_nest, target, use_record)?
                && !state.revoke_link(id_nest, target, use_record)?
                && !state.revoke_fault_route(id_nest, target, use_record)?
            {
                return Err(Error::Scope);
            }
            use_record.acknowledge_handoff(held);
            Ok(RevocationProgress::Pending)
        })?
    }
}
