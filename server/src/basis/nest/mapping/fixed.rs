//! Persistent address relations for a trusted, processor-local Bare CPU.
use super::*;
use crate::basis::{
    nest::{ContextPermit, FixedExclusion, Nest, NestManagement},
    pend::{HOLDING_TURNS, HoldingAccess},
};

impl Nest {
    pub fn prepay_fixed_exclusion(
        &self,
        id: ProjectionId,
        permit: crate::basis::pend::HoldingAccess<ContextPermit>,
        mode: TurnMode,
    ) -> Result<FixedExclusion, Error> {
        use crate::basis::pend::HOLDING_TURNS;
        let mut workspace = TurnWorkspace::<{ 1 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Nest");
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            let native = state.fixed_processor(id.context())?;
            if !native.is_current() {
                return Err(Error::Scope);
            }
            if state.record(id.context().nest())?.phase != Phase::Open
                || state.context_phase(id.context())? != Phase::Open
            {
                return Err(Error::Shut);
            }
            if state.fixed_exclusion.is_some() {
                return Err(Error::Capacity);
            }
            let range = state.mappings.original(id.mapping())?.range;
            state
                .projection_retained(id)?
                .then_some(())
                .ok_or(Error::Gone)?;
            state.allows_new_effect(range)?;
            let duty = FixedExclusion {
                projection: id,
                range,
            };
            state.fixed_exclusion = Some(duty);
            Ok(duty)
        })?
    }

    /// Withdraw the original projection at its committed revision. The
    /// original receiver survives its initiating holder and subsequent reuse.
    pub fn unproject_fixed(
        &self,
        id: ProjectionId,
        revision: u64,
        permit: HoldingAccess<ContextPermit>,
        receipt: &'static ProjectionRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Nest owner");
        receipt.plan(&mut plan);
        permit.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !permit
                .resolve(held)
                .map_err(Error::Pend)?
                .admits_unproject(id.context())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            state.fixed_processor(id.context())?;
            let view = state.view(id)?.projection;
            if view.revision != revision {
                return Err(Error::State);
            }
            if view
                .retirement
                .is_some_and(|original| !ptr::eq(original, receipt))
            {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, revision)?;
            let mut view = held.access(&self.state).expect("Nest").view(id)?;
            view.projection.retirement = Some(receipt);
            view.remove();
            Ok(())
        })?
    }

    /// Close the original view and attach its one-shot retirement receiver.
    pub fn unmap_fixed(
        &self,
        management: HoldingAccess<NestManagement>,
        id: MappingId,
        receipt: &'static MappingRetirement,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut ws = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.state).expect("Nest");
        receipt.plan(&mut plan);
        management.plan(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            if !management
                .resolve(held)
                .map_err(Error::Pend)?
                .owns(id.nest())
            {
                return Err(Error::Scope);
            }
            let state = held.access(&self.state).expect("Nest");
            let context = state
                .record(id.nest())?
                .custody
                .installed()
                .ok_or(Error::Scope)?;
            state.fixed_processor(context)?;
            let projection = state.at_endpoints(id, context)?.ok_or(Error::Gone)?;
            let record = state.mappings.original(id)?;
            if record.retirement.is_some_and(|r| !ptr::eq(r, receipt)) {
                return Err(Error::Busy);
            }
            receipt.attach(held, id, ())?;
            let state = held.access(&self.state).expect("Nest");
            state
                .mappings
                .original(id)
                .expect("original Mapping")
                .retirement = Some(receipt);
            state.mappings.close(id)?;
            state.view(projection)?.remove();
            Ok(())
        })?
    }
}
