//! Construction and reuse of an original Flat generation.
use super::{
    Error, Flat, FlatDelete, FlatId, FlatIssuer, FlatRetirement, FlatStorage, Generation, Instance,
    Outcome, PageCount, PageOffset, PageRange, PageSize, SlotStorage, Source, State, TurnLock,
    TurnMode, TurnWorkspace,
};
use crate::{
    basis::cage::{Directory, ObjectSlot, Published, ReturnedObject},
    utils::{identity::treaty::Location, sync::treaty::TurnAccess},
};
use core::{marker::PhantomData, ptr};

/// A private or returned Flat. The grant family fixes the sharing
/// protocol. Only ordinary objects can re-enter ordinary publication.
/// A supervisor can receive DELETE separately during ordinary publication.
pub struct FlatObject<D = FlatDelete, Permit = super::FlatPermit> {
    flat: Flat,
    delete: D,
    permit: PhantomData<Permit>,
}

impl<D, Permit> FlatObject<D, Permit> {
    pub(super) fn new(flat: Flat, delete: D) -> Self {
        Self {
            flat,
            delete,
            permit: PhantomData,
        }
    }
}

impl<Permit> FlatObject<FlatDelete, Permit> {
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
        let slot = self.flat.id.storage();
        let id = self.flat.id;
        let flat = self.flat.rebind();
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
                flat,
                FlatIssuer {
                    flat: id,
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
        storage: &'static mut SlotStorage<CAPACITY>,
    ) -> Result<Self, Error> {
        if CAPACITY == 0 {
            return Err(Error::Capacity);
        }
        let slots = super::Space::new(None, storage).map_err(|_| Error::Capacity)?;
        Ok(Self {
            state: TurnLock::new(State {
                instance: None,
                slots,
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
                    let (flat, delete) = self
                        .construct(held, pages, granule, retirement)?
                        .into_parts();
                    let (delete, receipt) = appoint(delete);
                    let reference = flat.rebind();
                    Ok::<_, Error>((FlatObject::new(flat, delete), (reference, receipt)))
                })?;
            let issuer = FlatIssuer {
                flat: flat.id,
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
        let id = state.next_identity(self)?;
        let flat = Flat { id, pages, granule };
        let delete = flat.install(held, retirement, None);
        Ok(FlatObject::new(flat, delete))
    }
}

impl State {
    /// A new FlatStorage may still move. Bind the namespace only once
    /// the original position is permanent. Retirement keeps its last issue.
    pub(super) fn next_identity(&self, storage: &'static FlatStorage) -> Result<FlatId, Error> {
        let generation = match (self.slots.records().scope(), self.phase()) {
            (None, super::Phase::Vacant) => Generation::FIRST,
            (Some(id), super::Phase::Retired) if ptr::eq(id.storage(), storage) => {
                Generation::next(Some(id.0.generation)).ok_or(Error::Exhausted)?
            }
            _ => return Err(Error::Conflict),
        };
        Ok(FlatId(Location {
            storage,
            generation,
        }))
    }
}

impl Flat {
    /// Publish the original Flat and its unique DELETE owner together.
    /// A source brings its independently consented DELETE grant. The
    /// dedicated receiver, supply and identity are checked before commit.
    pub(super) fn install(
        &self,
        held: &mut TurnAccess<'_>,
        retirement: &'static FlatRetirement,
        source: Option<Source>,
    ) -> FlatDelete {
        let state = held
            .access(&self.id.storage().state)
            .expect("original Flat slot");
        assert_eq!(state.next_identity(self.id.storage()), Ok(self.id));
        assert!(state.slots.is_empty());
        state
            .slots
            .advance_empty_scope(Some(self.id))
            .expect("settled Flat storage");
        state.instance = Some(Instance {
            issuance: Outcome::Ready(None),
            retirement,
            source,
        });
        retirement.publish(held, self)
    }
}
