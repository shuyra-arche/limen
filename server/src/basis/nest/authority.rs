//! Range-scoped reservation authority from the actual installed Nest owner.

use limen_treaty::model::InternalRange;

use crate::{
    basis::{
        authority::HoldingSource,
        cage::{CageOwner, LocalHandle, LocalReceive},
        pend::{
            DeliveryMode, Discovery, MAX_DEPTH, Revocation, RootHolding, RootRevoker, RootSlot,
        },
        table::LocalRoot,
    },
    metal::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};

use super::{
    Binding, Error, LocalNest, MappingId, Nest, NestId, Phase, SpanId, check_span_alignment,
};

/// RESERVE for one address window on one exact installed Internal Nest.
/// This role grants address reservation only.
#[derive(Clone, Copy)]
pub struct NestReserve {
    nest: NestId,
    window: InternalRange,
}

/// The original installed Nest constructor's root-issuance authority.
/// A Nest observation or Span reservation cannot construct an issuer.
pub struct NestIssuer(Binding);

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
        root: LocalRoot<'control, 'scope>,
    ) -> Result<(LocalNest<'control, 'scope>, NestIssuer), (LocalRoot<'control, 'scope>, Error)>
    {
        let local = self.publish(root)?;
        let issuer = NestIssuer(local.binding());
        Ok((local, issuer))
    }
}

impl Binding {
    fn check_current_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let state = held.access(self.state()).expect("original installed Nest");
        let record = state.record(self.id())?;
        if record.phase != Phase::Open {
            return Err(Error::Shut);
        }
        if !record.context.is_current() {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl NestIssuer {
    /// Install an independent, revocable RESERVE root in the supplied actual
    /// receiver. Every reservation still validates its exact native layout.
    pub fn issue_reserve(
        &self,
        receiver: &'static RootSlot<NestReserve>,
        window: InternalRange,
        mode: TurnMode,
    ) -> Result<(RootHolding<NestReserve>, RootRevoker), Error> {
        check_span_alignment(window)?;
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
        source: RootHolding<NestReserve>,
        receiver: &'static RootSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<RootHolding<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Share, mode)
    }

    /// Move the original reservation authorization to a supplied receiver.
    pub fn transfer_reserve(
        &self,
        source: RootHolding<NestReserve>,
        receiver: &'static RootSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<RootHolding<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, DeliveryMode::Transfer, mode)
    }

    pub fn share_reserve_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_reserve_to_cage(source.into(), owner, receive, DeliveryMode::Share, mode)
    }

    pub fn transfer_reserve_to_cage<'a>(
        &self,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        owner: &CageOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_reserve_to_cage(source.into(), owner, receive, DeliveryMode::Transfer, mode)
    }

    fn deliver_reserve_to_cage(
        &self,
        source: HoldingSource<'_, NestReserve>,
        owner: &CageOwner,
        receive: LocalReceive,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive).map_err(Error::Pend)?;
        let source = source.discover().map_err(Error::Pend)?;
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 6 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        delivery.plan(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let source = source.holding(held).map_err(Error::Pend)?;
            let permit = source.resolve(held).map_err(Error::Pend)?;
            if permit.nest != binding.id() {
                return Err(Error::Scope);
            }
            delivery
                .deliver(held, source, delivery_mode)
                .map_err(Error::Pend)
        })?
    }

    fn deliver_reserve(
        &self,
        source: RootHolding<NestReserve>,
        receiver: &'static RootSlot<NestReserve>,
        delivery_mode: DeliveryMode,
        mode: TurnMode,
    ) -> Result<RootHolding<NestReserve>, Error> {
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let permit = source.resolve(held).map_err(Error::Pend)?;
            if permit.nest != binding.id() {
                return Err(Error::Scope);
            }
            source
                .deliver(held, receiver, delivery_mode)
                .map_err(Error::Pend)
        })?
    }

    /// Issue a child with a range contained in the exact live parent.
    pub fn derive_reserve(
        &self,
        source: RootHolding<NestReserve>,
        receiver: &'static RootSlot<NestReserve>,
        window: InternalRange,
        mode: TurnMode,
    ) -> Result<(RootHolding<NestReserve>, RootRevoker), Error> {
        check_span_alignment(window)?;
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 4 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.nest != binding.id() || !parent.window.covers(window) {
                return Err(Error::Scope);
            }
            source
                .derive(held, receiver, NestReserve { window, ..parent })
                .map_err(Error::Pend)
        })?
    }

    /// Jointly publish a narrowed child in separately supplied root storage
    /// and install its first holding in the exact internal receiving slot.
    pub fn derive_reserve_to_cage(
        &self,
        source: RootHolding<NestReserve>,
        storage: &'static RootSlot<NestReserve>,
        owner: &CageOwner,
        receive: LocalReceive,
        window: InternalRange,
        mode: TurnMode,
    ) -> Result<(LocalHandle, RootRevoker), Error> {
        check_span_alignment(window)?;
        let delivery = owner.delivery(receive).map_err(Error::Pend)?;
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 6 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        delivery.plan(&mut plan);
        storage.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.nest != binding.id() || !parent.window.covers(window) {
                return Err(Error::Scope);
            }
            delivery
                .derive(held, source, storage, NestReserve { window, ..parent })
                .map_err(Error::Pend)
        })?
    }

    /// Deliver one outstanding revoke to its resident recovery owner.
    /// The affected Span or Mapping remains indexed through native retirement.
    pub fn advance_reservation_revoke(
        &self,
        revocation: &Revocation,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        let use_record = match revocation.discover(mode).map_err(Error::Pend)? {
            Discovery::Progress => return Ok(RevocationProgress::Pending),
            Discovery::Scanned => return Ok(RevocationProgress::Discovered),
            Discovery::Settled => return Ok(RevocationProgress::Settled),
            Discovery::Use(original) => original,
        };
        let binding = self.0;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        use_record.plan_branch(&mut plan);
        plan.acquire(mode, |held| {
            if !use_record.check_handoff(held).map_err(Error::Pend)? {
                return Ok(RevocationProgress::Pending);
            }
            let state = held.access(binding.state()).expect("original Nest");
            state.record(binding.id())?;
            let target = use_record.target();
            if let Some(key) = binding.id().use_identity::<SpanId>(target) {
                let id = SpanId(key);
                if state.spans.authorization(id)? != Some(use_record) {
                    return Err(Error::Scope);
                }
                state.spans.close(id)?;
            } else if let Some(key) = binding.id().use_identity::<MappingId>(target) {
                state.mappings.revoke(MappingId(key), use_record)?;
            } else {
                return Err(Error::Scope);
            }
            use_record.acknowledge_handoff(held);
            Ok(RevocationProgress::Pending)
        })?
    }
}

impl LocalNest<'_, '_> {
    /// Resume a previously accepted closure from the resident branch slot,
    /// independently of its issuer or the original revocation caller.
    pub fn advance_authorization_revoke(
        &self,
        branch: &'static RootSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        let closed = branch
            .resume_revocation()
            .map_err(Error::Pend)?
            .ok_or(Error::State)?;
        NestIssuer(self.binding()).advance_reservation_revoke(&closed, mode)
    }

    /// Reserve an ordinary span in the exact authorized window. Completion
    /// keeps the original Span's independent lifecycle and address ownership.
    pub fn reserve_span_authorized<'a>(
        &mut self,
        range: InternalRange,
        source: impl Into<HoldingSource<'a, NestReserve>>,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let source = source.into().discover().map_err(Error::Pend)?;
        let binding = self.binding();
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 4 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        source.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let reserve = source.holding(held).map_err(Error::Pend)?;
            let permit = reserve.resolve(held).map_err(Error::Pend)?;
            if permit.nest != binding.id() || !permit.window.covers(range) {
                return Err(Error::Scope);
            }
            let (position, id) = held
                .access(binding.state())
                .expect("original installed Nest")
                .spans
                .prepare(binding.id(), range)?;
            let registration = reserve
                .register_use(held, NestId::use_target::<SpanId>(id.0))
                .map_err(Error::Pend)?;
            held.access(binding.state())
                .expect("original installed Nest")
                .spans
                .publish(position, id, range, Some(registration));
            Ok(id)
        })?
    }
}
