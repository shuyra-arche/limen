//! Discovery of original retirement, detach and exact return acknowledgement.
use super::{
    CageLocator, CageOwner, Entry, Error, ObjectProgress, Published, ReturnCustody, ReturnedObject,
};
use crate::{
    basis::pend::Sweep,
    utils::sync::treaty::{TurnMode, TurnWorkspace},
};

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

impl<T: Send + 'static> ReturnedObject<T> {
    pub fn retire(&self, mode: TurnMode) -> Result<(), Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.slot.plan(&mut plan);
        self.origin.plan(&mut plan);
        plan.acquire(mode, |held| self.slot.finish_return(held, self.origin))?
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

impl CageOwner {
    pub(in crate::basis::cage) fn close_distribution(&self) -> Result<(), Error> {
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
    pub(in crate::basis::cage) fn advance_object(
        self,
        mode: TurnMode,
    ) -> Result<Option<Sweep>, Error> {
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
