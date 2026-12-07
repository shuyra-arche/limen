//! Construction and reuse of an original Flat generation.
use super::{
    Contract, Error, Flat, FlatDelete, FlatId, FlatIssuer, FlatRetirement, FlatStorage, Generation,
    HoldingIndex, HoldingStorage, Instance, Lifecycle, PageCount, PageOffset, PageRange, PageSize,
    State, TurnLock, TurnMode, TurnWorkspace,
};
use crate::{
    basis::cage::{Directory, ObjectSlot, Published, ReturnedObject},
    metal::sync::treaty::TurnAccess,
};
use core::ptr;

/// Private custody of an ordinary Flat generation. The constructor may keep
/// the independent DELETE receiver here or appoint a separate supervisor.
pub struct FlatObject<D = FlatDelete> {
    flat: Flat,
    delete: D,
}

impl FlatObject {
    pub fn into_parts(self) -> (Flat, FlatDelete) {
        (self.flat, self.delete)
    }
}

impl<D: Send + 'static> FlatObject<D> {
    /// Move this private or returned generation into a new sharing cycle.
    pub fn publish_in(
        self,
        home: Directory<'_>,
        position: &'static ObjectSlot<Self>,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, Published<Self>), (Self, Error)> {
        let slot = self.flat.slot;
        let id = self.flat.id;
        let pages = self.flat.pages;
        let granule = self.flat.granule;
        let mut original = Some(self);
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        plan.insert(&slot.state).expect("original Flat slot");
        position.plan_publication(home, &mut plan);
        let result = plan.acquire(mode, |held| {
            let state = held.access(&slot.state).expect("original Flat slot");
            state.check_instance(id)?;
            state.check_open()?;
            let published = position.publish_with(home, held, |_| {
                Ok::<_, Error>(original.take().expect("private Flat"))
            })?;
            Ok((
                Flat {
                    id,
                    pages,
                    granule,
                    slot,
                },
                FlatIssuer {
                    flat: id,
                    pages,
                    origin: published.origin(),
                },
                published,
            ))
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (original.expect("unpublished Flat"), error))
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

impl FlatStorage {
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

    /// Create the private instance and its prepaid independent termination position.
    pub fn create_private(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<FlatObject, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        plan.insert(&self.state).expect("original Flat slot");
        retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            self.construct(held, pages, granule, retirement)
        })?
    }

    /// The original Cage holds the complete object including its private DELETE authority.
    pub fn publish_in(
        &'static self,
        home: Directory<'_>,
        position: &'static FlatObjectSlot,
        pages: PageCount,
        granule: PageSize,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, Published<FlatObject>), Error> {
        self.publish_object(
            home,
            &position.object,
            pages,
            granule,
            &position.retirement,
            mode,
            |delete| (delete, ()),
        )
        .map(|(flat, issuer, published, ())| (flat, issuer, published))
    }

    /// The constructor explicitly appoints a separate DELETE supervisor. The
    /// Cage holds the unique disposition for any subsequent sharing cycle.
    pub fn publish_supervised(
        &'static self,
        home: Directory<'_>,
        position: &'static ObjectSlot<FlatObject<()>>,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, Published<FlatObject<()>>, FlatDelete), Error> {
        self.publish_object(home, position, pages, granule, retirement, mode, |delete| {
            ((), delete)
        })
    }

    fn publish_object<D: Send, R>(
        &'static self,
        home: Directory<'_>,
        object: &'static ObjectSlot<FlatObject<D>>,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
        appoint: impl FnOnce(FlatDelete) -> (D, R),
    ) -> Result<(Flat, FlatIssuer, Published<FlatObject<D>>, R), Error> {
        let mut work = TurnWorkspace::<6>::new();
        let mut plan = work.plan();
        object.plan_publication(home, &mut plan);
        plan.insert(&self.state).expect("original Flat slot");
        retirement.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let (published, (flat, receipt)) =
                object.publish_with_receipt(home, held, |held, _| {
                    let FlatObject { flat, delete } =
                        self.construct(held, pages, granule, retirement)?;
                    let (delete, receipt) = appoint(delete);
                    let reference = Flat {
                        id: flat.id,
                        pages,
                        granule,
                        slot: self,
                    };
                    Ok::<_, Error>((FlatObject { flat, delete }, (reference, receipt)))
                })?;
            let issuer = FlatIssuer {
                flat: flat.id,
                pages,
                origin: published.origin(),
            };
            Ok((flat, issuer, published, receipt))
        })?
    }

    fn construct(
        &'static self,
        held: &mut TurnAccess<'_>,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
    ) -> Result<FlatObject, Error> {
        PageRange::new(PageOffset::new(0), PageOffset::new(pages.get())).ok_or(Error::Capacity)?;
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
        let delete = retirement.publish(held, &flat);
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
