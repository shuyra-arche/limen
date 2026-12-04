//! Construction and reuse of an original Flat generation.
use super::{
    Contract, Error, Flat, FlatDelete, FlatId, FlatIssuer, FlatRetirement, FlatSlot, Generation,
    HoldingIndex, HoldingStorage, Instance, Lifecycle, PageCount, PageOffset, PageRange, PageSize,
    State, TurnLock, TurnMode, TurnWorkspace,
};
use core::ptr;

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
        let full = PageRange::new(PageOffset::new(0), PageOffset::new(pages.get()))
            .ok_or(Error::Capacity)?;
        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("original Flat slot");
        retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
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
            Ok((flat, FlatIssuer { flat: id, pages }, delete))
        })?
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
