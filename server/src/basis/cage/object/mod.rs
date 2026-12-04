//! The publishing directory owns typed custody until the prepaid return
//! position has accepted it. Old Pend roots retain only their Origin slot.
use super::{CageOwner, CageRef, CageStorage, Error, Generation, Phase};
use crate::{
    basis::pend::{Origin, OriginSlot},
    metal::sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    },
};

// Even a full directory can seal all Origins using the same four Turn
// nodes required to publish a fresh child.
pub(super) const OBJECTS: usize = 3;

enum Custody<T> {
    Vacant,
    Resident(Origin, T),
    Returned(Origin, Option<T>),
}

pub struct ObjectSlot<T> {
    origin: OriginSlot,
    custody: TurnLock<Custody<T>>,
}

impl<T> ObjectSlot<T> {
    pub const fn new() -> Self {
        Self {
            origin: OriginSlot::new(),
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
    fn detach(&'static self, held: &mut TurnAccess<'_>, origin: Origin) -> Result<(), Error>;
}

impl<T: Send> ReturnCustody for ObjectSlot<T> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.custody);
    }
    fn detach(&'static self, held: &mut TurnAccess<'_>, origin: Origin) -> Result<(), Error> {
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
pub(super) struct Entry {
    pub(super) origin: Origin,
    custody: &'static dyn ReturnCustody,
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.origin == other.origin
    }
}
impl Eq for Entry {}

/// Management qualification for precisely one publication in the original directory.
pub struct Published<T: 'static> {
    home: CageRef,
    slot: &'static ObjectSlot<T>,
    origin: Origin,
}

impl<T: Send + 'static> Published<T> {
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

    /// Advance an already revoked publication. True means its original typed
    /// owner can take the returned object, even if old holders still exist.
    pub fn advance(&self, mode: TurnMode) -> Result<bool, Error> {
        if self.slot.is_returned(self.origin)? {
            return Ok(true);
        }
        let entry = Entry {
            origin: self.origin,
            custody: self.slot,
        };
        entry.advance(self.home, mode)
    }
}

/// The original supplier can recover a handoff after the publisher disappears.
/// The qualification stays bound to this exact Origin across slot reuse.
pub struct ReturnedObject<T: 'static> {
    slot: &'static ObjectSlot<T>,
    origin: Origin,
}

impl<T: Send + 'static> ReturnedObject<T> {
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
            if !matches!(held.access(&self.slot.custody), Some(Custody::Returned(key, None)) if *key == self.origin) { return Err(Error::Gone); }
            self.origin.retire(held)?;
            *held.access(&self.slot.custody).expect("protected return position") = Custody::Vacant;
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

    fn is_returned(&self, origin: Origin) -> Result<bool, Error> {
        self.custody.acquire(|s| match s {
            Custody::Resident(key, _) if *key == origin => Ok(false),
            Custody::Returned(key, _) if *key == origin => Ok(true),
            _ => Err(Error::Gone),
        })?
    }
}

impl Entry {
    fn advance(self, home: CageRef, mode: TurnMode) -> Result<bool, Error> {
        self.origin.advance(mode)?;
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        home.plan(&mut plan);
        self.origin.plan(&mut plan);
        self.custody.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = home.locked(held)?;
            let Some(index) = state.objects.iter().position(|e| *e == Some(self)) else {
                return Ok(true);
            };
            if !self.origin.drained(held)? {
                return Ok(false);
            }
            self.custody.detach(held, self.origin)?;
            home.locked(held).expect("protected directory").objects[index] = None;
            Ok(true)
        })?
    }
}

impl CageOwner {
    /// Construct a fresh child directly in the parent's directory. All three
    /// positions are supplied in advance. The slot owns the return capacity.
    pub fn publish_cage(
        &self,
        storage: &'static CageStorage,
        slot: &'static ObjectSlot<CageOwner>,
        mode: TurnMode,
    ) -> Result<Published<CageOwner>, Error> {
        let home = self.reference();
        let mut work = TurnWorkspace::<4>::new();
        let mut plan = work.plan();
        home.plan(&mut plan);
        let _ = plan.insert(&storage.state);
        slot.plan(&mut plan);
        slot.origin.plan(&mut plan);
        plan.acquire(mode, |held| {
            let directory = home.locked(held)?;
            directory.check_open()?;
            let index = directory
                .objects
                .iter()
                .position(Option::is_none)
                .ok_or(Error::Capacity)?;
            if !matches!(held.access(&slot.custody), Some(Custody::Vacant)) {
                return Err(Error::Installed);
            }
            let child = held.access(&storage.state).ok_or(Error::Protection)?;
            if child.phase != Phase::Vacant {
                return Err(Error::Installed);
            }
            Generation::next(child.generation).ok_or(Error::Exhausted)?;
            let origin = slot.origin.publish(held)?;
            let child = storage
                .initialize(
                    held.access(&storage.state).expect("protected child"),
                    Phase::Open,
                )
                .expect("preflighted fresh Cage");
            *held.access(&slot.custody).expect("protected custody") =
                Custody::Resident(origin, CageOwner(child));
            home.locked(held).expect("protected directory").objects[index] = Some(Entry {
                origin,
                custody: slot,
            });
            Ok(Published { home, slot, origin })
        })?
    }

    pub(super) fn close_distribution(&self) -> Result<(), Error> {
        let home = self.reference();
        let snapshot = home.storage.state.acquire(|s| {
            home.check(s)?;
            Ok::<_, Error>(s.objects)
        })??;
        let mut work = TurnWorkspace::<{ OBJECTS + 1 }>::new();
        let mut plan = work.plan();
        home.plan(&mut plan);
        for e in snapshot.iter().flatten() {
            e.origin.plan(&mut plan);
        }
        plan.acquire(TurnMode::Fast, |held| {
            let state = home.locked(held)?;
            if state.objects != snapshot {
                return Err(Error::Turn(TurnAcquireError::Busy));
            }
            for e in snapshot.iter().flatten() {
                e.origin.seal(held).expect("directory retains this Origin");
            }
            home.locked(held).expect("protected directory").phase = Phase::Shutting;
            Ok(())
        })?
    }
}

impl CageRef {
    pub(super) fn advance_object(self, mode: TurnMode) -> Result<(), Error> {
        let entry = self.storage.state.acquire(|s| {
            self.check(s)?;
            if s.phase != Phase::Shutting {
                return Err(Error::NotShutting);
            }
            let index = (0..OBJECTS)
                .map(|n| (s.next_object + n) % OBJECTS)
                .find(|&n| s.objects[n].is_some());
            Ok(index.map(|n| {
                s.next_object = (n + 1) % OBJECTS;
                s.objects[n].unwrap()
            }))
        })??;
        if let Some(entry) = entry {
            let mut work = TurnWorkspace::<2>::new();
            let mut plan = work.plan();
            self.plan(&mut plan);
            entry.origin.plan(&mut plan);
            let present = plan.acquire(mode, |held| {
                if !self.locked(held)?.objects.contains(&Some(entry)) {
                    return Ok(false);
                }
                entry.origin.revoke(held)?;
                Ok::<_, Error>(true)
            })??;
            if present {
                entry.advance(self, mode)?;
            }
        }
        Ok(())
    }
}

impl Published<CageOwner> {
    pub fn reference(&self) -> Result<CageRef, Error> {
        self.slot.custody.acquire(|s| match s {
            Custody::Resident(key, owner) if *key == self.origin => Ok(owner.reference()),
            _ => Err(Error::Gone),
        })?
    }

    pub fn issue_bind(
        &self,
        receiver: &'static crate::basis::pend::DirectSlot<super::CageBind>,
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
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            child.locked(held)?.check_open()?;
            Ok(self
                .origin
                .issue(held, receiver, super::CageBind::new(child))?)
        })?
    }
}
