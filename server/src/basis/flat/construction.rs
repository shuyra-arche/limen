//! Construction and reuse of an original Flat generation.
use super::{
    Contract, Error, Flat, FlatDelete, FlatId, FlatIssuer, FlatRetirement, FlatSlot, Generation,
    HoldingIndex, HoldingStorage, Instance, Lifecycle, PageCount, PageOffset, PageRange, PageSize,
    State, TurnLock, TurnMode, TurnWorkspace,
};
use crate::{
    basis::cage::{CageOwner, ObjectSlot, Published, ReturnedObject},
    metal::sync::treaty::TurnAccess,
};
use core::ptr;

/// Private custody of an ordinary Flat generation and its independent DELETE
/// receiver. Only the typed return position can hand this pair to its successor.
pub struct FlatObject {
    flat: Flat,
    delete: FlatDelete,
}

impl FlatObject {
    pub fn into_parts(self) -> (Flat, FlatDelete) {
        (self.flat, self.delete)
    }
}

/// Prepaid publication and return storage. The DELETE receiver is private
/// during shared use so it cannot be recovered independently of the handoff.
pub struct FlatObjectSlot {
    object: ObjectSlot<FlatObject>,
    retirement: FlatRetirement,
}

impl FlatObjectSlot {
    pub const fn new() -> Self {
        Self {
            object: ObjectSlot::new(),
            retirement: FlatRetirement::new(),
        }
    }

    pub fn returned(&'static self) -> Result<Option<ReturnedObject<FlatObject>>, Error> {
        Ok(self.object.returned()?)
    }
}

impl Default for FlatObjectSlot {
    fn default() -> Self {
        Self::new()
    }
}

impl FlatSlot {
    pub fn new<const CAPACITY: usize>(
        storage: &'static mut HoldingStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let identity = ptr::from_ref(storage).addr();
        let id = FlatId {
            slot: identity,
            generation: Generation::FIRST,
        };
        let holdings = HoldingIndex::new(id, storage)?;
        Ok(Self {
            identity,
            state: TurnLock::new(State {
                instance: None,
                holdings,
            }),
        })
    }

    /// Publish the new instance and its original independent full-range
    /// DELETE owner in the same commit.
    pub fn publish(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, FlatDelete), Error> {
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("original Flat slot");
        retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let FlatObject { flat, delete } = self.construct(held, pages, granule, retirement)?;
            let issuer = FlatIssuer {
                flat: flat.id,
                pages,
                origin: None,
            };
            Ok((flat, issuer, delete))
        })?
    }

    pub fn publish_in(
        &'static self,
        home: &CageOwner,
        position: &'static FlatObjectSlot,
        pages: PageCount,
        granule: PageSize,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, Published<FlatObject>), Error> {
        let home = home.reference();
        let mut work = TurnWorkspace::<6>::new();
        let mut plan = work.plan();
        position.object.plan_publication(home, &mut plan);
        plan.insert(&self.state).expect("original Flat slot");
        position.retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let published = position.object.publish_with(home, held, |held| {
                self.construct(held, pages, granule, &position.retirement)
            })?;
            let id = held
                .access(&self.state)
                .expect("protected Flat")
                .instance()?
                .id;
            let binding = Flat {
                id,
                pages,
                granule,
                slot: self,
            };
            let issuer = FlatIssuer {
                flat: id,
                pages,
                origin: Some(published.origin()),
            };
            Ok((binding, issuer, published))
        })?
    }

    fn construct(
        &'static self,
        held: &mut TurnAccess<'_>,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
    ) -> Result<FlatObject, Error> {
        let full = PageRange::new(PageOffset::new(0), PageOffset::new(pages.get()))
            .ok_or(Error::Capacity)?;
        retirement.preflight_publication(held)?;
        let state = held.access(&self.state).expect("original Flat slot");
        let id = self.next_identity(state)?;
        self.install(state, id, Contract::Ordinary);
        let flat = Flat {
            id,
            pages,
            granule,
            slot: self,
        };
        let delete = retirement.publish(held, &flat, full);
        Ok(FlatObject { flat, delete })
    }

    pub(super) fn next_identity(&self, state: &State) -> Result<FlatId, Error> {
        let generation = match &state.instance {
            None => Generation::FIRST,
            Some(instance) if instance.lifecycle == Lifecycle::Retired => {
                Generation::next(Some(instance.id.generation)).ok_or(Error::Exhausted)?
            }
            Some(_) => return Err(Error::Conflict),
        };
        Ok(FlatId {
            slot: self.identity,
            generation,
        })
    }

    pub(super) fn install(&self, state: &mut State, id: FlatId, contract: Contract) {
        assert_eq!(self.next_identity(state), Ok(id));
        assert!(state.holdings.is_empty());
        if state.instance.is_some() {
            state.holdings.recycle(id);
        }
        state.instance = Some(Instance {
            id,
            lifecycle: Lifecycle::Open,
            contract,
        });
    }
}
