//! Publication of an Internal address domain before native installation.
use super::{
    ContextId, ContextPermit, ContextPublication, Error, Nest, NestId, Phase, Progress, Record,
    State,
};
use crate::basis::cage::{Directory, ObjectRoots, ObjectSlot, Published, ReturnedObject};
use crate::basis::pend::{
    BranchRevoker, HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess, RootSupply,
};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::ptr;
use limen_treaty::model::NestRange;

pub(in crate::basis) struct FoundingSeal(());

/// Initial authority to create logical Contexts, attach the installed profile
/// and close this exact Nest. Its stable storage pays for closure at publication.
#[derive(Clone, Copy)]
pub struct NestManagement(NestId);

impl NestManagement {
    pub(crate) fn id(self) -> NestId {
        self.0
    }
    pub(crate) fn owns(self, nest: NestId) -> bool {
        self.0 == nest
    }
}

/// A stable, prepaid successor position. Publication installs the original
/// close duty here before any ordinary rights can be exercised.
pub struct NestClose {
    original: TurnLock<Option<NestId>>,
    object: ObjectSlot<NestOwner>,
}

/// Sole fallback close qualification, delivered to the supplier on detachment.
pub struct NestOwner {
    nest: &'static Nest,
    id: NestId,
    close: &'static NestClose,
}

impl NestOwner {
    pub fn id(&self) -> NestId {
        self.id
    }
    pub fn shut(&self, mode: TurnMode) -> Result<(), Error> {
        self.close.shut(self.nest, self.id, mode)
    }
    pub fn acknowledge(&self, mode: TurnMode) -> Result<(), Error> {
        self.close.acknowledge(self.nest, self.id, mode)
    }
}

pub struct NestPublication {
    pub id: NestId,
    pub management: HoldingAccess<NestManagement>,
    pub revoker: BranchRevoker,
    pub object: Published<NestOwner>,
}

impl NestClose {
    pub const fn with_roots<const N: usize>(roots: &'static mut ObjectRoots<N>) -> Self {
        Self {
            original: TurnLock::new(None),
            object: ObjectSlot::with_roots(roots),
        }
    }

    pub const fn new() -> Self {
        Self {
            original: TurnLock::new(None),
            object: ObjectSlot::new(),
        }
    }

    pub fn original(&self) -> Result<Option<NestId>, Error> {
        Ok(self.original.acquire(|original| *original)?)
    }

    pub fn returned(&'static self) -> Result<Option<ReturnedObject<NestOwner>>, Error> {
        Ok(self.object.returned()?)
    }

    fn with_original<R>(
        &self,
        nest: &Nest,
        id: NestId,
        mode: TurnMode,
        action: impl FnOnce(&mut Option<NestId>, &mut State) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut space = TurnWorkspace::<2>::new();
        let mut plan = space.plan();
        plan.insert(&self.original).expect("original close duty");
        plan.insert(&nest.state).expect("original Nest");
        plan.acquire(mode, |held| {
            if id.scope != ptr::from_ref(nest).addr() {
                return Err(Error::Scope);
            }
            let (original, state) = held
                .access_pair(&self.original, &nest.state)
                .expect("paid close duty and Nest");
            if *original != Some(id) {
                return Err(Error::Gone);
            }
            action(original, state)
        })?
    }

    fn shut(&self, nest: &Nest, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |_, state| state.shut_nest(id))
    }

    /// Only retirement of the original generation frees this position.
    fn acknowledge(&self, nest: &Nest, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |original, state| {
            if state.record(id).is_ok() {
                return Err(Error::Busy);
            }
            *original = None;
            Ok(())
        })
    }
}

impl Default for NestClose {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub(crate) fn shut_nest(&mut self, id: NestId) -> Result<(), Error> {
        let record = self.record_mut(id)?;
        if record.phase == Phase::Open {
            record.phase = Phase::Shutting;
        }
        Ok(())
    }

    pub(crate) fn next_nest(&self, nest: &Nest) -> Result<NestId, Error> {
        if self.record.is_some()
            || !self.contexts.is_empty()
            || !self.address.spans.is_empty()
            || !self.address.mappings.is_empty()
        {
            return Err(Error::Busy);
        }
        Ok(NestId {
            scope: ptr::from_ref(nest).addr(),
            generation: Generation::next(self.generation).ok_or(Error::Exhausted)?,
        })
    }
}

/// Directory and prepaid successor supplied together by the actual publisher.
#[derive(Clone, Copy)]
pub struct NestDestination<'a> {
    directory: Directory<'a>,
    close: &'static NestClose,
}

impl<'a> NestDestination<'a> {
    pub fn new(directory: Directory<'a>, close: &'static NestClose) -> Self {
        Self { directory, close }
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.close.object.plan_publication(self.directory, plan);
        plan.insert(&self.close.original)
            .expect("original close position");
    }

    pub(super) fn publish_first<P: Copy + Send + Sync>(
        self,
        nest: &'static Nest,
        held: &mut TurnAccess<'_>,
        id: NestId,
        domain: Option<NestRange>,
        supply: RootSupply<P>,
        permit: P,
        seal: impl crate::basis::qualification::Founding<NestOwner, P>,
        finish: impl FnOnce(&mut TurnAccess<'_>),
    ) -> Result<(Published<NestOwner>, HoldingAccess<P>, BranchRevoker), Error> {
        let close = self.close;
        if held
            .access(&close.original)
            .expect("original close position")
            .is_some()
        {
            return Err(Error::Busy);
        }
        supply.preflight(held).map_err(Error::Pend)?;
        let (object, (grant, revoker)) = close.object.publish_group(
            self.directory,
            held,
            1,
            |_, _| Ok::<_, Error>(NestOwner { nest, id, close }),
            |held, group, origin, owner| {
                let result = group.install(held, supply, permit);
                let state = held.access(&nest.state).expect("original Nest");
                state.generation = Some(id.generation);
                state.record = Some(Record {
                    id,
                    domain,
                    origin,
                    phase: Phase::Open,
                    recoverable_refs: 0,
                });
                *held
                    .access(&close.original)
                    .expect("original close position") = Some(id);
                finish(held);
                (owner, result)
            },
            seal,
        )?;
        Ok((object, grant, revoker))
    }
}

impl Nest {
    /// A native owner can create another Context without the Nest management
    /// grant. Include the same original Origin in that owner's final Turn.
    pub(crate) fn plan_origin(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(origin) = self
            .state
            .acquire(|state| state.record.as_ref().map(|r| r.origin))?
        {
            origin.plan(plan);
        }
        Ok(())
    }

    pub(super) fn origin_held(
        &self,
        held: &mut TurnAccess<'_>,
        id: NestId,
    ) -> Result<crate::basis::pend::RootRef, Error> {
        Ok(held
            .access(&self.state)
            .ok_or(Error::Pend(crate::basis::pend::Error::Protection))?
            .record(id)?
            .origin)
    }

    /// Publish the logical address domain, its first management grant and
    /// the actual fallback close owner under one Turn.
    pub fn publish_empty(
        &'static self,
        destination: Directory<'_>,
        domain: NestRange,
        supply: RootSupply<NestManagement>,
        close: &'static NestClose,
        mode: TurnMode,
    ) -> Result<NestPublication, Error> {
        // Directory and its authority, custody, Origin, Nest, close receiver,
        // independent management holding and actual Pend pool.
        let mut space = TurnWorkspace::<8>::new();
        let mut plan = space.plan();
        let destination = NestDestination::new(destination, close);
        destination.plan(&mut plan);
        plan.insert(&self.state).expect("original Nest");
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            let id = held
                .access(&self.state)
                .expect("original Nest")
                .next_nest(self)?;
            let (object, management, revoker) = destination.publish_first(
                self,
                held,
                id,
                Some(domain),
                supply,
                NestManagement(id),
                FoundingSeal(()),
                |_| {},
            )?;
            Ok(NestPublication {
                id,
                management,
                revoker,
                object,
            })
        })?
    }

    /// Publish a logical Context with its first grant and independent close position.
    pub fn create_empty_context(
        &self,
        management: HoldingAccess<NestManagement>,
        initial: ContextPublication,
        mode: TurnMode,
    ) -> Result<(ContextId, HoldingAccess<ContextPermit>, BranchRevoker), Error> {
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
                .0;
            let id = held
                .access(&self.state)
                .expect("original Nest")
                .prepare_context(nest)?;
            let (grant, revoker) =
                initial.publish(self, held, ContextPermit::empty_management(id))?;
            held.access(&self.state)
                .expect("original Nest")
                .publish_empty_context(id);
            Ok((id, grant, revoker))
        })?
    }

    /// After the exact Context closes, any successor can return its logical slot.
    pub fn retire_empty_context(&self, id: ContextId) -> Result<(), Error> {
        self.state
            .acquire(|state| state.settle_rootless_context(id))?
    }

    pub fn shut_empty(
        &self,
        management: HoldingAccess<NestManagement>,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut space = TurnWorkspace::<{ 1 + HOLDING_AUTHORITY_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = space.plan_with_pins(&mut pins);
        plan.insert(&self.state).expect("original Nest");
        management.plan_authority(&mut plan).map_err(Error::Pend)?;
        plan.acquire(mode, |held| {
            let id = management.resolve(held).map_err(Error::Pend)?.0;
            held.access(&self.state)
                .expect("original Nest")
                .shut_nest(id)
        })?
    }

    /// Inspect a bounded set of logical obligations. Native owners advance separately.
    pub fn advance_retirement(&self, id: NestId) -> Result<Progress, Error> {
        self.state.acquire(|state| {
            match state.begin_drain(id) {
                Ok(()) => (),
                Err(Error::Busy) => return Ok(Progress::Pending),
                Err(error) => return Err(error),
            }
            if state.drain_rootless_context(id)? {
                return Ok(Progress::Pending);
            }
            if !state.address.spans.is_empty()
                || !state.address.mappings.is_empty()
                || state.has_exclusions()
            {
                return Ok(Progress::Pending);
            }
            state.record = None;
            Ok(Progress::Retired)
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/construction.rs"]
mod tests;
