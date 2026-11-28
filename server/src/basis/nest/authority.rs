//! Range-scoped reservation authority from the actual installed Nest owner.

use limen_treaty::model::InternalRange;

use crate::{
    basis::pend::{RootHolding, RootRevoker, RootSlot},
    metal::{
        memory::mmu::treaty::LocalRoot,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

use super::{Binding, Error, LocalNest, Nest, NestId, Phase, SpanId, check_span_alignment};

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
}

impl LocalNest<'_, '_> {
    /// Reserve an ordinary span in the exact authorized window. Completion
    /// keeps the original Span's independent lifecycle and address ownership.
    pub fn reserve_span_authorized(
        &mut self,
        range: InternalRange,
        reserve: RootHolding<NestReserve>,
        mode: TurnMode,
    ) -> Result<SpanId, Error> {
        self.check_span_reservation(range)?;
        let binding = self.binding();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(binding.state())
            .expect("original installed Nest");
        reserve.plan(&mut plan);
        plan.acquire(mode, |held| {
            binding.check_current_open(held)?;
            let permit = reserve.resolve(held).map_err(Error::Pend)?;
            if permit.nest != binding.id() || !permit.window.covers(range) {
                return Err(Error::Scope);
            }
            held.access(binding.state())
                .expect("original installed Nest")
                .spans
                .reserve(binding.id(), range)
        })?
    }
}
