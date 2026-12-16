//! Publication of an Internal address domain before native installation.
use super::{Domain, Entry, Error, Nest, NestId, NestLocator, NestStorage, Phase, State};
use crate::basis::cage::{Directory, ObjectRoots, ObjectSlot, Published, ReturnedObject};
use crate::basis::pend::{BranchRevoker, HoldingAccess, RootSupply};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::ptr;
use limen_treaty::model::NestRange;

pub(in crate::basis) struct FoundingSeal(());

/// Initial authority to create logical Decks, attach the installed profile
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
    locator: NestLocator<'static>,
    close: &'static NestClose,
}

impl NestOwner {
    pub fn id(&self) -> NestId {
        self.locator.id()
    }
    pub fn shut(&self, mode: TurnMode) -> Result<(), Error> {
        self.close.shut(self.locator.slot, self.locator.id(), mode)
    }
    pub fn acknowledge(&self, mode: TurnMode) -> Result<(), Error> {
        self.close
            .acknowledge(self.locator.slot, self.locator.id(), mode)
    }
}

pub struct NestPublication {
    pub locator: NestLocator<'static>,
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
        nest: &NestStorage,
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

    fn shut(&self, nest: &NestStorage, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |_, state| {
            state.nest_mut(id)?.close();
            Ok(())
        })
    }

    /// Only retirement of the original generation frees this position.
    fn acknowledge(&self, nest: &NestStorage, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(nest, id, mode, |original, state| {
            if state.nest(id).is_ok() {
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
    pub(crate) fn next_nest(&self, nest: &NestStorage) -> Result<NestId, Error> {
        let Entry::Vacant(last) = self.entry else {
            return Err(Error::Busy);
        };
        if !self.decks.is_empty() || !self.address.is_settled() {
            return Err(Error::Busy);
        }
        Ok(NestId {
            scope: ptr::from_ref(nest).addr(),
            generation: Generation::next(last).ok_or(Error::Exhausted)?,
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
        nest: &'static NestStorage,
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
            |_, _| {
                Ok::<_, Error>(NestOwner {
                    locator: nest.locate(id),
                    close,
                })
            },
            |held, group, origin, owner| {
                let result = group.install(held, supply, permit);
                let state = held.access(&nest.state).expect("original Nest");
                state.entry = Entry::Occupied(Nest {
                    id,
                    domain: domain.map_or(Domain::FromRoot, Domain::Window),
                    origin,
                    phase: Phase::Living,
                    seats: 0,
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

impl NestStorage {
    /// A native owner can create another Deck without the Nest management
    /// grant. Include the same original Origin in that owner's final Turn.
    pub(crate) fn plan_origin(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if let Some(origin) = self
            .state
            .acquire(|state| state.entry.current().map(|r| r.origin))?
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
            .nest(id)?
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
                locator: self.locate(id),
                management,
                revoker,
                object,
            })
        })?
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/nest/construction.rs"]
mod tests;
