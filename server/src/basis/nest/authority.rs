//! Range-scoped reservation authority from the actual installed Nest owner.

use limen_treaty::model::NestRange;

use crate::{
    basis::pend::{Discovery, HOLDING_TURNS, HoldingAccess, Sweep},
    cross::ReserveIssuer,
    metal::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};

use super::{ContextRef, Error, NestId, NestWorker, Phase, SpanId};

/// RESERVE for one address window on one exact installed Internal Nest.
/// This role grants address reservation only.
#[derive(Clone, Copy)]
pub struct NestReserve {
    nest: NestId,
    window: NestRange,
}

impl NestReserve {
    pub(crate) fn for_window(nest: NestId, window: NestRange) -> Self {
        Self { nest, window }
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

    #[cfg(target_arch = "riscv64")]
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

impl ContextRef {
    pub(crate) fn open_processor_context(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<super::Context, Error> {
        let state = held.access(self.state()).expect("original installed Nest");
        let record = state.record(self.id())?;
        if record.phase != Phase::Open {
            return Err(Error::Shut);
        }
        let (phase, native) = state.active_context(self.context())?;
        if phase != Phase::Open {
            return Err(Error::Shut);
        }
        Ok(native)
    }
}

impl<'control, 'scope> NestWorker<'control, 'scope> {
    /// Borrow the actual installed Usage through a reservation issuance operation.
    pub fn reserve_issuer(&self) -> ReserveIssuer<'_, 'control, 'scope> {
        ReserveIssuer::new(self.binding(), &self.native.root, self.qualification())
    }

    /// Deliver one outstanding revoke to its resident recovery owner.
    /// The affected Span or Mapping remains indexed through native retirement.
    pub fn advance_reservation_revoke(
        &self,
        revocation: &Sweep,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        self.advance_revoke(revocation, mode)
    }

    /// Hand an original Span, Projection or Requester registration to its resident owner.
    /// The logical and native retirement paths retain their own obligations.
    pub fn advance_revoke(
        &self,
        revocation: &Sweep,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        self.locator
            .slot
            .advance_revoke(self.id(), revocation, mode)
    }
}

impl super::Nest {
    /// Hand an exact registered use to its original address owner, including
    /// an owner with only a Fixed Context and no translated worker.
    pub fn advance_revoke(
        &self,
        id_nest: super::NestId,
        revocation: &Sweep,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        let use_record = match revocation.discover(mode).map_err(Error::Pend)? {
            Discovery::Progress => return Ok(RevocationProgress::Pending),
            Discovery::Scanned => return Ok(RevocationProgress::Discovered),
            Discovery::Settled => return Ok(RevocationProgress::Settled),
            Discovery::Use(original) => original,
        };
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Nest");
        use_record.plan_branch(&mut plan);
        plan.acquire(mode, |held| {
            if !use_record.check_handoff(held).map_err(Error::Pend)? {
                return Ok(RevocationProgress::Pending);
            }
            let state = held.access(&self.state).expect("original Nest");
            state.record(id_nest)?;
            let target = use_record.target();
            if let Some(key) = id_nest.use_identity::<SpanId>(target) {
                let id = SpanId(key);
                if state.spans.authorization(id)? != Some(use_record) {
                    return Err(Error::Scope);
                }
                state.spans.close(id)?;
            } else if let Some(id) = state.projection_target(id_nest, target) {
                state.revoke_projection(id, use_record)?;
            } else if !state.revoke_recovery(id_nest, target, use_record)?
                && !state.revoke_requester(id_nest, target, use_record)?
            {
                #[cfg(target_arch = "riscv64")]
                if !state.revoke_fault_route(id_nest, target, use_record)? {
                    return Err(Error::Scope);
                }
                #[cfg(not(target_arch = "riscv64"))]
                return Err(Error::Scope);
            }
            use_record.acknowledge_handoff(held);
            Ok(RevocationProgress::Pending)
        })?
    }
}

impl NestWorker<'_, '_> {
    /// Reserve an ordinary span in the exact authorized window. Completion
    /// keeps the original Span's independent lifecycle and address ownership.
    pub fn reserve_span_authorized(
        &mut self,
        range: NestRange,
        source: HoldingAccess<NestReserve>,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let mut workspace = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        self.plan_span_reservation(&mut plan);
        source.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| self.reserve_span_held(held, range, source))?
    }

    pub(crate) fn plan_span_reservation(&self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(self.binding().state());
    }

    pub(crate) fn reserve_span_held(
        &self,
        held: &mut TurnAccess<'_>,
        range: NestRange,
        reserve: HoldingAccess<NestReserve>,
    ) -> Result<SpanId, Error> {
        let binding = self.binding();
        if !binding.open_processor_context(held)?.is_current() {
            return Err(Error::Scope);
        }
        let permit = reserve.resolve(held).map_err(Error::Pend)?;
        if permit.nest != binding.id() || !permit.window.covers(range) {
            return Err(Error::Scope);
        }
        let state = held
            .access(binding.state())
            .expect("original installed Nest");
        state.check_reservation(range)?;
        let (position, id) = state.spans.prepare(binding.id(), range)?;
        let registration = reserve
            .register_use(held, NestId::use_target::<SpanId>(id.0))
            .map_err(Error::Pend)?;
        held.access(binding.state())
            .expect("original installed Nest")
            .spans
            .publish(position, id, range, Some(registration));
        Ok(id)
    }
}
