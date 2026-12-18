//! Original publication and prepaid closure of a Nest and its Decks.
mod deck;

use super::{Error, Nest, NestId, NestLocator, NestStorage, Phase, State};
use crate::basis::cage::{Directory, ObjectRoots, ObjectSlot, Published, ReturnedObject};
use crate::basis::pend::{BranchRevoker, HoldingAccess, RootSupply};
use crate::utils::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};
pub use deck::{DeckClose, DeckPublication};
pub(in crate::basis) use deck::{FoundingSeal as DeckFoundingSeal, IssueSeal as DeckIssueSeal};
use limen_treaty::model::NestRange;

pub(in crate::basis) struct FoundingSeal(());

impl HoldingAccess<NestId> {
    /// A bare identity locates the original Nest but never proves access.
    /// Resolve the held branch before comparing it with the target. New
    /// Decks require the stronger distribution check at their own gate.
    pub(crate) fn check_management(
        self,
        held: &mut TurnAccess<'_>,
        target: NestId,
    ) -> Result<(), Error> {
        if self.resolve(held).map_err(Error::Pend)? != target {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

/// The duty may outlive its first grantee. A Deck needs only its exact
/// key. A Nest also receives its original private object on detachment.
pub struct Close<Id, Object = ()> {
    original: TurnLock<Option<Id>>,
    object: Object,
}

impl<Id: Copy + Eq, Object> Close<Id, Object> {
    const fn empty(object: Object) -> Self {
        Self {
            original: TurnLock::new(None),
            object,
        }
    }

    pub fn original(&self) -> Result<Option<Id>, Error> {
        Ok(self.original.acquire(|original| *original)?)
    }

    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.original)
            .expect("original close position");
    }

    fn check_empty(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if held
            .access(&self.original)
            .expect("original close position")
            .is_some()
        {
            return Err(Error::Busy);
        }
        Ok(())
    }

    fn install(&self, held: &mut TurnAccess<'_>, id: Id) {
        let original = held
            .access(&self.original)
            .expect("original close position");
        assert!(original.is_none());
        *original = Some(id);
    }

    // A foreign candidate must not supply absence as proof of retirement.
    // The caller pairs each issued identity with its original Nest scope.
    fn with_original(
        &self,
        binding: NestLocator<'_>,
        id: Id,
        mode: TurnMode,
        action: impl FnOnce(&mut Option<Id>, &mut State) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if !binding.id().names_storage(binding.slot) {
            return Err(Error::Scope);
        }
        let mut space = TurnWorkspace::<2>::new();
        let mut plan = space.plan();
        plan.insert(&self.original).expect("original close duty");
        plan.insert(binding.state()).expect("original Nest");
        plan.acquire(mode, |held| {
            let (original, state) = held
                .access_pair(&self.original, binding.state())
                .expect("paid close duty and Nest");
            if *original != Some(id) {
                return Err(Error::Gone);
            }
            action(original, state)
        })?
    }
}

pub type NestClose = Close<NestId, ObjectSlot<NestOwner>>;

/// Sole fallback close qualification, delivered to the supplier on detachment.
pub struct NestOwner {
    id: NestId,
    close: &'static NestClose,
}

impl NestOwner {
    pub fn id(&self) -> NestId {
        self.id
    }
    pub fn shut(&self, mode: TurnMode) -> Result<(), Error> {
        self.close.shut(self.id, mode)
    }
    pub fn acknowledge(&self, mode: TurnMode) -> Result<(), Error> {
        self.close.acknowledge(self.id, mode)
    }
}

pub struct NestPublication {
    pub locator: NestLocator<'static>,
    /// The first holding authorizes management of this exact generation.
    pub management: HoldingAccess<NestId>,
    pub revoker: BranchRevoker,
    pub object: Published<NestOwner>,
}

impl NestClose {
    pub const fn with_roots<const N: usize>(roots: &'static mut ObjectRoots<N>) -> Self {
        Self::empty(ObjectSlot::with_roots(roots))
    }

    pub const fn new() -> Self {
        Self::empty(ObjectSlot::new())
    }

    pub fn returned(&'static self) -> Result<Option<ReturnedObject<NestOwner>>, Error> {
        Ok(self.object.returned()?)
    }

    fn shut(&self, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(id.storage().locate(id), id, mode, |_, state| {
            state.nest_mut(id)?.close();
            Ok(())
        })
    }

    /// Only retirement of the original generation frees this position.
    fn acknowledge(&self, id: NestId, mode: TurnMode) -> Result<(), Error> {
        self.with_original(id.storage().locate(id), id, mode, |original, state| {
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
    pub(crate) fn next_nest(&self, storage: &'static NestStorage) -> Result<NestId, Error> {
        if !storage.protects(self) {
            return Err(Error::Scope);
        }
        if self.entry.state.is_some() || !self.decks.is_empty() || !self.address_settled() {
            return Err(Error::Busy);
        }
        Ok(NestId::at(
            storage,
            self.entry.next_generation().ok_or(Error::Exhausted)?,
        ))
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
        self.close.plan(plan);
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
        if !id.names_storage(nest) {
            return Err(Error::Scope);
        }
        let close = self.close;
        close.check_empty(held)?;
        supply.preflight(held).map_err(Error::Pend)?;
        let (object, (grant, revoker)) = close.object.publish_group(
            self.directory,
            held,
            1,
            |_, _| Ok::<_, Error>(NestOwner { id, close }),
            |held, group, origin, owner| {
                let result = group.install(held, supply, permit);
                let state = held.access(&nest.state).expect("original Nest");
                state.entry.advance(
                    id.generation(),
                    Some(Nest {
                        domain,
                        origin,
                        phase: Phase::Living,
                    }),
                );
                close.install(held, id);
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
            .acquire(|state| state.entry.state.as_ref().map(|r| r.origin))?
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
        supply: RootSupply<NestId>,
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
                id,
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
#[path = "../../../../tests/basis/nest/construction.rs"]
mod tests;
