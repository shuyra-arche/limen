//! Range-scoped reservation authority from the actual installed Nest owner.

use limen_treaty::model::InternalRange;

use crate::{
    basis::{
        pend::{
            Discovery, LocalHandle, LocalReceive, MAX_DEPTH, RootHolding, RootRevoker, RootSlot,
            SpaceOwner, SpaceSource,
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
    ) -> Result<(RootHolding<NestReserve>, RootRevoker<NestReserve>), Error> {
        check_span_alignment(window)?;
        let binding = self.0;
        let permit = NestReserve {
            nest: binding.id(),
            window,
        };
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        receiver.plan(&mut plan);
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
        self.deliver_reserve(source, receiver, false, mode)
    }

    /// Move the original reservation authorization to a supplied receiver.
    pub fn transfer_reserve(
        &self,
        source: RootHolding<NestReserve>,
        receiver: &'static RootSlot<NestReserve>,
        mode: TurnMode,
    ) -> Result<RootHolding<NestReserve>, Error> {
        self.deliver_reserve(source, receiver, true, mode)
    }

    pub fn share_reserve_to_space(
        &self,
        source: RootHolding<NestReserve>,
        owner: &SpaceOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_reserve_to_space(source, None, owner, receive, false, mode)
    }

    pub fn transfer_reserve_to_space(
        &self,
        source: RootHolding<NestReserve>,
        owner: &SpaceOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        self.deliver_reserve_to_space(source, None, owner, receive, true, mode)
    }

    /// Move a held local capability between actual namespaces in one Turn.
    pub fn transfer_reserve_between_spaces(
        &self,
        source: (SpaceSource<'_>, LocalHandle),
        owner: &SpaceOwner,
        receive: LocalReceive,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let original = source.0.holding(source.1).map_err(Error::Pend)?;
        self.deliver_reserve_to_space(original, Some(source), owner, receive, true, mode)
    }

    fn deliver_reserve_to_space(
        &self,
        source: RootHolding<NestReserve>,
        original_space: Option<(SpaceSource<'_>, LocalHandle)>,
        owner: &SpaceOwner,
        receive: LocalReceive,
        transfer: bool,
        mode: TurnMode,
    ) -> Result<LocalHandle, Error> {
        let delivery = owner.delivery(receive).map_err(Error::Pend)?;
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 6 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.plan(&mut plan);
        delivery.plan(&mut plan);
        if let Some((space, _)) = original_space {
            space.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let permit = source.resolve(held).map_err(Error::Pend)?;
            if permit.nest != binding.id() {
                return Err(Error::Scope);
            }
            if let Some((space, handle)) = original_space {
                space
                    .check_holding(held, handle, source)
                    .map_err(Error::Pend)?;
            }
            delivery.check(held).map_err(Error::Pend)?;
            let holding = source
                .deliver(held, delivery.receiver(), transfer)
                .map_err(Error::Pend)?;
            if let Some((space, handle)) = original_space {
                space.complete_transfer(held, handle);
            }
            Ok(delivery.publish(held, holding))
        })?
    }

    fn deliver_reserve(
        &self,
        source: RootHolding<NestReserve>,
        receiver: &'static RootSlot<NestReserve>,
        transfer: bool,
        mode: TurnMode,
    ) -> Result<RootHolding<NestReserve>, Error> {
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        source.plan(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let permit = source.resolve(held).map_err(Error::Pend)?;
            if permit.nest != binding.id() {
                return Err(Error::Scope);
            }
            source
                .deliver(held, receiver, transfer)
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
    ) -> Result<(RootHolding<NestReserve>, RootRevoker<NestReserve>), Error> {
        check_span_alignment(window)?;
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 3 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        source.plan(&mut plan);
        receiver.plan(&mut plan);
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
    pub fn derive_reserve_to_space(
        &self,
        source: RootHolding<NestReserve>,
        storage: &'static RootSlot<NestReserve>,
        owner: &SpaceOwner,
        receive: LocalReceive,
        window: InternalRange,
        mode: TurnMode,
    ) -> Result<(LocalHandle, RootRevoker<NestReserve>), Error> {
        check_span_alignment(window)?;
        let delivery = owner.delivery(receive).map_err(Error::Pend)?;
        let binding = self.0;
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 5 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state()).expect("original Nest");
        source.plan(&mut plan);
        delivery.plan(&mut plan);
        storage.plan(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let parent = source.resolve(held).map_err(Error::Pend)?;
            if parent.nest != binding.id() || !parent.window.covers(window) {
                return Err(Error::Scope);
            }
            delivery.check(held).map_err(Error::Pend)?;
            let (holding, revoker) = source
                .derive_to(
                    held,
                    storage,
                    delivery.receiver(),
                    NestReserve { window, ..parent },
                )
                .map_err(Error::Pend)?;
            Ok((delivery.publish(held, holding), revoker))
        })?
    }

    /// Deliver one outstanding revoke to its resident recovery owner.
    /// The affected Span or Mapping remains indexed through native retirement.
    pub fn advance_reservation_revoke(
        &self,
        revoker: &RootRevoker<NestReserve>,
        mode: TurnMode,
    ) -> Result<RevocationProgress, Error> {
        let use_record = match revoker.discover(mode).map_err(Error::Pend)? {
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
    pub fn reserve_span_authorized(
        &mut self,
        range: InternalRange,
        reserve: RootHolding<NestReserve>,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.reserve_span_by(range, reserve, None, mode)
    }

    pub fn reserve_span_in_space(
        &mut self,
        range: InternalRange,
        space: SpaceSource<'_>,
        handle: LocalHandle,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        let reserve = space.holding(handle).map_err(Error::Pend)?;
        self.reserve_span_by(range, reserve, Some((space, handle)), mode)
    }

    fn reserve_span_by(
        &mut self,
        range: InternalRange,
        reserve: RootHolding<NestReserve>,
        namespace: Option<(SpaceSource<'_>, LocalHandle)>,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let binding = self.binding();
        let mut workspace = TurnWorkspace::<{ MAX_DEPTH + 4 }>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        reserve.plan(&mut plan);
        if let Some((space, _)) = namespace {
            space.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            if let Some((space, handle)) = namespace {
                space
                    .check_holding(held, handle, reserve)
                    .map_err(Error::Pend)?;
            }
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
