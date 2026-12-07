//! The publishing directory owns typed custody until the prepaid return
//! position has accepted it. Old direct Pend branches retain only the authorization Root.
/// Only the actual issuer may create an independent root.
pub(in crate::basis) struct IssueSeal(());
pub(in crate::basis) struct PublicationSeal(());

use super::{CageLocator, CageOwner, CageStorage, Error};
use crate::{
    basis::pend::{PendPool, RecordCursor, RecordDiscovery, Root, RootRef, RootSupply, Sweep},
    metal::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};

const OBJECTS: usize = 3;

enum Custody<T> {
    Vacant,
    Resident(RootRef, T),
    Returned(RootRef, Option<T>),
}

pub struct ObjectSlot<T> {
    origin: Root,
    custody: TurnLock<Custody<T>>,
}

impl<T> ObjectSlot<T> {
    pub const fn with_roots<const N: usize>(roots: &'static mut super::ObjectRoots<N>) -> Self {
        Self {
            origin: Root::supplied(roots),
            custody: TurnLock::new(Custody::Vacant),
        }
    }

    pub const fn new() -> Self {
        Self {
            origin: Root::new(),
            custody: TurnLock::new(Custody::Vacant),
        }
    }
}
impl<T> Default for ObjectSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

trait ReturnCustody: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn detach(&'static self, held: &mut TurnAccess<'_>, origin: RootRef) -> Result<(), Error>;
}

impl<T: Send> ReturnCustody for ObjectSlot<T> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.custody);
    }
    fn detach(&'static self, held: &mut TurnAccess<'_>, origin: RootRef) -> Result<(), Error> {
        let s = held.access(&self.custody).ok_or(Error::Protection)?;
        if !matches!(s, Custody::Resident(key, _) if *key == origin) {
            return Err(Error::Gone);
        }
        let Custody::Resident(_, value) = core::mem::replace(s, Custody::Vacant) else {
            unreachable!()
        };
        *s = Custody::Returned(origin, Some(value));
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Entry {
    origin: RootRef,
    custody: &'static dyn ReturnCustody,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.origin == other.origin
    }
}
impl Eq for Entry {}

/// Directory entries and their own round-robin retirement position.
pub(super) struct Objects {
    entries: [Option<Entry>; OBJECTS],
    next: usize,
}

impl Objects {
    pub(super) const EMPTY: Self = Self {
        entries: [None; OBJECTS],
        next: 0,
    };

    pub(super) fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }

    fn next(&mut self) -> Option<Entry> {
        let index = (0..OBJECTS)
            .map(|n| (self.next + n) % OBJECTS)
            .find(|&n| self.entries[n].is_some())?;
        self.next = (index + 1) % OBJECTS;
        self.entries[index]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectProgress {
    Pending,
    AwaitUse(Sweep),
    Detached,
}

/// Management qualification for precisely one publication in the original directory.
pub struct Published<T: 'static> {
    home: CageLocator,
    slot: &'static ObjectSlot<T>,
    origin: RootRef,
}

impl<T: Send + 'static> Published<T> {
    pub(in crate::basis) fn plan_custody(&self, plan: &mut TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }

    pub(in crate::basis) fn resident<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a T, Error> {
        match held.access(&self.slot.custody).ok_or(Error::Protection)? {
            Custody::Resident(origin, value) if *origin == self.origin => Ok(value),
            _ => Err(Error::Gone),
        }
    }

    /// Edit only the domain object in the exact protected resident custody.
    /// The directory and Root remain owned by Cage and Pend.
    pub(in crate::basis) fn update_resident<R>(
        &self,
        held: &mut TurnAccess<'_>,
        update: impl FnOnce(&mut T) -> R,
    ) -> Result<R, Error> {
        match held.access(&self.slot.custody).ok_or(Error::Protection)? {
            Custody::Resident(origin, value) if *origin == self.origin => Ok(update(value)),
            _ => Err(Error::Gone),
        }
    }

    pub fn seal(&self, mode: TurnMode) -> Result<(), Error> {
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        self.origin.plan(&mut plan);
        plan.acquire(mode, |held| Ok(self.origin.seal(held)?))?
    }

    pub fn revoke(&self, mode: TurnMode) -> Result<(), Error> {
        let mut work = TurnWorkspace::<1>::new();
        let mut plan = work.plan();
        self.origin.plan(&mut plan);
        plan.acquire(mode, |held| Ok(self.origin.revoke(held)?))?
    }

    /// Advance an already revoked publication or identify the sweep awaiting a domain handoff.
    pub fn advance(&self, mode: TurnMode) -> Result<ObjectProgress, Error> {
        if self.slot.is_returned(self.origin)? {
            return Ok(ObjectProgress::Detached);
        }
        let entry = Entry {
            origin: self.origin,
            custody: self.slot,
        };
        entry.advance(self.home, mode)
    }
}

/// The original supplier can recover a handoff after the publisher disappears.
/// The qualification stays bound to this exact RootRef across slot reuse.
pub struct ReturnedObject<T: 'static> {
    slot: &'static ObjectSlot<T>,
    origin: RootRef,
}

impl<T: Send + 'static> ReturnedObject<T> {
    /// Recover the original publication's pooled roots after custody was
    /// returned. The exact Origin remains qualified by this return receipt.
    pub fn discover_root<P: Copy + Send + Sync>(
        &self,
        supply: &'static PendPool<P>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<P>, Error> {
        Ok(supply.discover_root(self.origin, cursor, budget)?)
    }

    pub fn take(&self) -> Result<T, Error> {
        self.slot.custody.acquire(|s| match s {
            Custody::Returned(key, value) if *key == self.origin => value.take().ok_or(Error::Gone),
            _ => Err(Error::Gone),
        })?
    }

    pub fn retire(&self, mode: TurnMode) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.slot.plan(&mut plan);
        self.origin.plan(&mut plan);
        plan.acquire(mode, |held| {
            let custody = held.access(&self.slot.custody).ok_or(Error::Protection)?;
            if !matches!(custody, Custody::Returned(key, None) if *key == self.origin) {
                return Err(Error::Gone);
            }
            self.origin.retire(held)?;
            let custody = held
                .access(&self.slot.custody)
                .expect("protected return position");
            *custody = Custody::Vacant;
            Ok(())
        })?
    }
}

impl<T> ObjectSlot<T> {
    pub fn returned(&'static self) -> Result<Option<ReturnedObject<T>>, Error> {
        Ok(self.custody.acquire(|state| match state {
            Custody::Returned(origin, _) => Some(ReturnedObject {
                slot: self,
                origin: *origin,
            }),
            _ => None,
        })?)
    }

    fn is_returned(&self, origin: RootRef) -> Result<bool, Error> {
        self.custody.acquire(|s| match s {
            Custody::Resident(key, _) if *key == origin => Ok(false),
            Custody::Returned(key, _) if *key == origin => Ok(true),
            _ => Err(Error::Gone),
        })?
    }
}

/// A freshly constructed private Cage. Its sole owner must choose between
/// keeping private management and moving it into an open directory.
#[must_use]
pub struct PrivateCage(pub(super) CageOwner);

impl PrivateCage {
    pub fn id(&self) -> super::CageId {
        self.0.reference().id()
    }
    pub fn into_owner(self) -> CageOwner {
        self.0
    }
}

/// A publication position borrowed from the real private owner or the manager
/// of its currently resident object. A CageLocator alone cannot publish objects.
#[derive(Clone, Copy)]
pub struct Directory<'owner> {
    home: CageLocator,
    authority: Option<&'owner RootRef>,
}

/// Original authority retained by a staged constructor until it rechecks the directory.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) struct DirectoryAppointment {
    home: CageLocator,
    authority: Option<RootRef>,
}

impl Directory<'_> {
    pub(in crate::basis) fn appoint(self) -> DirectoryAppointment {
        DirectoryAppointment {
            home: self.home,
            authority: self.authority.copied(),
        }
    }
}

impl DirectoryAppointment {
    pub(in crate::basis) fn directory(&self) -> Directory<'_> {
        Directory {
            home: self.home,
            authority: self.authority.as_ref(),
        }
    }
}

impl CageOwner {
    pub fn directory(&self) -> Directory<'_> {
        Directory {
            home: self.reference(),
            authority: None,
        }
    }
}

impl Published<CageOwner> {
    pub fn directory(&self) -> Result<Directory<'_>, Error> {
        Ok(Directory {
            home: self.reference()?,
            authority: Some(&self.origin),
        })
    }
}

impl<T: Send + 'static> ObjectSlot<T> {
    pub(in crate::basis) fn plan_publication(
        &'static self,
        destination: Directory<'_>,
        plan: &mut TurnPlan<'_, '_>,
    ) {
        destination.home.plan(plan);
        if let Some(authority) = destination.authority {
            authority.plan(plan);
        }
        self.plan(plan);
        self.origin.plan(plan);
    }

    pub(in crate::basis) fn check_publication(
        &self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        roots: usize,
    ) -> Result<usize, Error> {
        if let Some(authority) = destination.authority {
            authority.check_distribution(held).map_err(Error::from)?;
        }
        let home = destination.home;
        let directory = home.locked(held)?;
        directory.check_open()?;
        let index = directory
            .objects
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        if !matches!(held.access(&self.custody), Some(Custody::Vacant)) {
            return Err(Error::Installed);
        }
        self.origin.check_capacity(held, roots)?;
        Ok(index)
    }

    /// Reserve all directory and RootRef capacity before the domain constructor
    /// consumes its private material. The commit keeps the same protection.
    pub(in crate::basis) fn publish_with<E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        construct: impl FnOnce(&mut TurnAccess<'_>) -> Result<T, E>,
    ) -> Result<Published<T>, E> {
        self.publish_with_receipt(destination, held, |held, _| {
            construct(held).map(|value| (value, ()))
        })
        .map(|(published, ())| published)
    }

    pub(in crate::basis) fn publish_with_receipt<R, E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        construct: impl FnOnce(&mut TurnAccess<'_>, RootRef) -> Result<(T, R), E>,
    ) -> Result<(Published<T>, R), E> {
        self.publish_object(destination, held, 0, construct)
    }

    /// The original constructor appoints both object construction and the
    /// entire preflighted founding group. No partial group result can escape.
    pub(in crate::basis) fn publish_group<Permit, R, O, E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        grants: usize,
        prepare: impl FnOnce(&mut TurnAccess<'_>, RootRef) -> Result<R, E>,
        complete: impl FnOnce(
            &mut TurnAccess<'_>,
            &mut crate::basis::pend::Founding<Permit>,
            RootRef,
            R,
        ) -> (T, O),
        _seal: impl crate::basis::qualification::Founding<T, Permit>,
    ) -> Result<(Published<T>, O), E>
    where
        Permit: Copy + Send + Sync + 'static,
    {
        let index = self.check_publication(destination, held, grants)?;
        let home = destination.home;
        let candidate = self.origin.candidate(held).map_err(Error::from)?;
        let prepared = prepare(held, candidate)?;
        let origin = self
            .origin
            .publish(held, &home.storage.distribution, home.generation)
            .expect("preflighted Root");
        assert!(origin == candidate);
        let (object, result) = origin.found(held, grants, PublicationSeal(()), |held, group| {
            complete(held, group, origin, prepared)
        });
        Ok((
            self.install_publication(held, home, index, origin, object),
            result,
        ))
    }

    fn publish_object<R, E: From<Error>>(
        &'static self,
        destination: Directory<'_>,
        held: &mut TurnAccess<'_>,
        grants: usize,
        construct: impl FnOnce(&mut TurnAccess<'_>, RootRef) -> Result<(T, R), E>,
    ) -> Result<(Published<T>, R), E> {
        let index = self.check_publication(destination, held, grants)?;
        let home = destination.home;
        let candidate = self.origin.candidate(held).map_err(Error::from)?;
        let (object, receipt) = construct(held, candidate)?;
        let origin = self
            .origin
            .publish(held, &home.storage.distribution, home.generation)
            .expect("preflighted Root");
        assert!(origin == candidate);
        Ok((
            self.install_publication(held, home, index, origin, object),
            receipt,
        ))
    }

    fn install_publication(
        &'static self,
        held: &mut TurnAccess<'_>,
        home: CageLocator,
        index: usize,
        origin: RootRef,
        object: T,
    ) -> Published<T> {
        *held.access(&self.custody).expect("protected custody") = Custody::Resident(origin, object);
        home.locked(held)
            .expect("protected directory")
            .objects
            .entries[index] = Some(Entry {
            origin,
            custody: self,
        });
        Published {
            home,
            slot: self,
            origin,
        }
    }
}

impl<T> Published<T> {
    pub(crate) fn owned_by(&self, owner: &CageOwner) -> bool {
        self.home == owner.reference()
    }

    pub(in crate::basis) fn origin(&self) -> RootRef {
        self.origin
    }

    /// Discover only roots belonging to this exact publishing Origin.
    /// This is a retirement observation, not distribution authority.
    pub fn discover_root<P: Copy + Send + Sync>(
        &self,
        supply: &'static PendPool<P>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<P>, Error> {
        Ok(supply.discover_root(self.origin, cursor, budget)?)
    }
}

impl Entry {
    fn advance(self, home: CageLocator, mode: TurnMode) -> Result<ObjectProgress, Error> {
        if let Some(sweep) = self.origin.advance(mode)? {
            return Ok(ObjectProgress::AwaitUse(sweep));
        }
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        home.plan(&mut plan);
        self.origin.plan(&mut plan);
        self.custody.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = home.locked(held)?;
            let Some(index) = state.objects.entries.iter().position(|e| *e == Some(self)) else {
                return Ok(ObjectProgress::Detached);
            };
            if !self.origin.drained(held)? {
                return Ok(ObjectProgress::Pending);
            }
            self.custody.detach(held, self.origin)?;
            home.locked(held)
                .expect("protected directory")
                .objects
                .entries[index] = None;
            Ok(ObjectProgress::Detached)
        })?
    }
}

impl Directory<'_> {
    /// Transfer an already constructed private child. A rejected or contended
    /// publication returns the original child with the same identity.
    pub fn publish_private(
        self,
        child: PrivateCage,
        slot: &'static ObjectSlot<CageOwner>,
        mode: TurnMode,
    ) -> Result<Published<CageOwner>, (PrivateCage, Error)> {
        let reference = child.0.reference();
        let mut child = Some(child);
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        reference.plan(&mut plan);
        slot.plan_publication(self, &mut plan);
        let result = plan.acquire(mode, |held| {
            slot.publish_with(self, held, |held| {
                reference.locked(held)?.check_open()?;
                Ok(child.take().expect("original private child").into_owner())
            })
        });
        result
            .map_err(Error::from)
            .and_then(core::convert::identity)
            .map_err(|error| (child.expect("unpublished private child"), error))
    }

    /// Construct a fresh child directly in the parent's directory. All three
    /// positions are supplied in advance. The slot owns the return capacity.
    pub fn publish_cage(
        self,
        storage: &'static CageStorage,
        slot: &'static ObjectSlot<CageOwner>,
        mode: TurnMode,
    ) -> Result<Published<CageOwner>, Error> {
        let mut work = TurnWorkspace::<5>::new();
        let mut plan = work.plan();
        slot.plan_publication(self, &mut plan);
        let _ = plan.insert(&storage.state);
        plan.acquire(mode, |held| {
            slot.publish_with(self, held, |held| {
                let child = held.access(&storage.state).ok_or(Error::Protection)?;
                storage.initialize_open(child).map(CageOwner)
            })
        })?
    }
}

impl CageOwner {
    pub(super) fn close_distribution(&self) -> Result<(), Error> {
        let home = self.reference();
        home.storage.state.acquire(|state| {
            home.check(state)?;
            home.storage.distribution.shut();
            state.lifecycle.shut();
            Ok(())
        })?
    }
}

impl CageLocator {
    pub(super) fn advance_object(self, mode: TurnMode) -> Result<Option<Sweep>, Error> {
        let entry = self.storage.state.acquire(|s| {
            self.check(s)?;
            s.lifecycle.cursor()?;
            Ok::<_, Error>(s.objects.next())
        })??;
        if let Some(entry) = entry {
            let mut work = TurnWorkspace::<2>::new();
            let mut plan = work.plan();
            self.plan(&mut plan);
            entry.origin.plan(&mut plan);
            let present = plan.acquire(mode, |held| {
                if !self.locked(held)?.objects.entries.contains(&Some(entry)) {
                    return Ok(false);
                }
                entry.origin.revoke(held)?;
                Ok::<_, Error>(true)
            })??;
            if present && let ObjectProgress::AwaitUse(sweep) = entry.advance(self, mode)? {
                return Ok(Some(sweep));
            }
        }
        Ok(None)
    }
}

impl Published<CageOwner> {
    pub fn reference(&self) -> Result<CageLocator, Error> {
        self.slot.custody.acquire(|s| match s {
            Custody::Resident(key, owner) if *key == self.origin => Ok(owner.reference()),
            _ => Err(Error::Gone),
        })?
    }

    /// Issue BIND directly from a shared Pend pool to an independent holding.
    pub fn issue_bind(
        &self,
        supply: RootSupply<super::CageBind>,
        mode: TurnMode,
    ) -> Result<
        (
            crate::basis::pend::HoldingAccess<super::CageBind>,
            crate::basis::pend::BranchRevoker,
        ),
        Error,
    > {
        let child = self.reference()?;
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        self.origin.plan(&mut plan);
        child.plan(&mut plan);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            child.locked(held)?.check_open()?;
            Ok(supply.issue(
                held,
                self.origin,
                super::CageBind::new(child),
                IssueSeal(()),
                |_, _| {},
            )?)
        })?
    }
}
