//! Range-scoped reservation authority from the actual installed Nest owner.

use limen_treaty::model::NestRange;

use crate::{
    basis::{
        cell::table::CellPage,
        pend::{
            BranchRevoker, DeliveryMode, DirectSlot, Discovery, HOLDING_TURNS, HoldingAccess, Sweep,
        },
    },
    metal::{
        memory::mmu::internal::Usage,
        sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use super::{ContextRef, Error, Nest, NestId, NestWorker, Phase, SpanId};

/// RESERVE for one address window on one exact installed Internal Nest.
/// This role grants address reservation only.
#[derive(Clone, Copy)]
pub struct NestReserve {
    nest: NestId,
    window: NestRange,
}

#[cfg(target_arch = "riscv64")]
impl NestReserve {
    pub(super) fn admits(self, nest: NestId, range: NestRange) -> bool {
        self.nest == nest && self.window.covers(range)
    }
}

/// The original installed Nest constructor's root-issuance authority.
/// A Nest observation or Span reservation cannot construct an issuer.
pub struct NestIssuer(ContextRef);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RevocationProgress {
    Pending,
    Discovered,
    Settled,
}

impl Nest {
    /// Publish the actual installed root and retain authority for this specific
    /// instance's reservation roots. The unique original root is consumed.
    pub fn publish_with_issuer<'control, 'scope>(
        &'static self,
        root: Usage<'control, 'scope, CellPage>,
        initial: super::ContextPublication,
        mode: TurnMode,
    ) -> Result<
        (
            NestWorker<'control, 'scope>,
            NestIssuer,
            HoldingAccess<super::ContextPermit>,
            BranchRevoker,
        ),
        (Usage<'control, 'scope, CellPage>, Error),
    > {
        let (local, permit, revoker) = self.publish(root, initial, mode)?;
        let issuer = NestIssuer(local.binding());
        Ok((local, issuer, permit, revoker))
    }
}

impl ContextRef {
    fn check_current_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original installed Nest");
        let record = state.record(self.id())?;
        if record.phase != Phase::Open {
            return Err(Error::Shut);
        }
        let (phase, native) = state.active_context(self.context())?;
        if phase != Phase::Open {
            return Err(Error::Shut);
        }
        if !native.is_current() {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl NestIssuer {
    pub(super) fn for_binding(binding: ContextRef) -> Self {
        Self(binding)
    }

    /// Install an independent, revocable RESERVE root in the supplied actual
    /// receiver. Every reservation still validates its exact native layout.
    pub fn issue_reserve(
        &self,
        receiver: &'static DirectSlot<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let binding = self.0;
        let permit = NestReserve {
            nest: binding.id(),
            window,
        };
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            receiver.publish(held, permit).map_err(Error::Pend)
        })?
    }

    /// Share the original reservation authorization with a supplied receiver.
    pub fn share_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Share, mode)
    }

    /// Move the original reservation authorization to a supplied receiver.
    pub fn transfer_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Transfer, mode)
    }

    pub(crate) fn plan_reserve_issuer(&self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(self.0.state());
    }

    pub(crate) fn check_reserve_delivery(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<NestReserve>,
    ) -> Result<NestReserve, Error> {
        self.0.check_current_open(held)?;
        let permit = source.resolve(held).map_err(Error::Pend)?;
        if permit.nest != self.0.id() {
            return Err(Error::Scope);
        }
        Ok(permit)
    }

    pub(crate) fn check_reserve_derivation(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<NestReserve>,
        window: NestRange,
    ) -> Result<NestReserve, Error> {
        let parent = self.check_reserve_delivery(held, source)?;
        if !parent.window.covers(window) {
            return Err(Error::Scope);
        }
        Ok(NestReserve { window, ..parent })
    }

    fn deliver_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<HoldingAccess<NestReserve>, Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 2 }>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan);
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.check_reserve_delivery(held, source)?;
            source
                .deliver(held, receiver, delivery_mode)
                .map_err(Error::Pend)
        })?
    }

    /// Issue a child with a range contained in the exact live parent.
    pub fn derive_reserve(
        &self,
        source: HoldingAccess<NestReserve>,
        receiver: &'static DirectSlot<NestReserve>,
        window: NestRange,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<NestReserve>, BranchRevoker), Error> {
        let mut workspace = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut plan = workspace.plan();
        self.plan_reserve_issuer(&mut plan);
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let narrowed = self.check_reserve_derivation(held, source, window)?;
            receiver.derive(held, source, narrowed).map_err(Error::Pend)
        })?
    }
}

impl NestWorker<'_, '_> {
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
        self.binding
            .nest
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
        binding.check_current_open(held)?;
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
