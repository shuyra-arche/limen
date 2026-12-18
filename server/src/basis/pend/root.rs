//! Stable authorization roots supplied by a publishing Cage object.
use super::{Error, PendLocator, Sweep, SweepProgress};
use crate::basis::cage::PublicationSeal;
use crate::utils::{
    identity::treaty::{Generation, LocalPosition, Location, Outcome},
    index::slots::Storage,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::{
    convert::Infallible,
    num::NonZeroU32,
    ptr,
    sync::atomic::{AtomicU32, Ordering},
};

/// Owned by the publishing directory. A generation opens once and never
/// reopens. All directory transitions already hold its state lock.
pub(in crate::basis) struct DistributionGate(AtomicU32);

impl DistributionGate {
    pub(in crate::basis) const fn new() -> Self {
        Self(AtomicU32::new(0))
    }

    pub(in crate::basis) fn open(&self, generation: Generation) {
        self.0
            .store(NonZeroU32::from(generation).get(), Ordering::Release);
    }

    pub(in crate::basis) fn shut(&self) {
        self.0.store(0, Ordering::Release);
    }

    fn admits(&self, generation: Generation) -> bool {
        self.0.load(Ordering::Acquire) == NonZeroU32::from(generation).get()
    }
}

/// Additional root capacity explicitly supplied for a publication.
pub struct RootIndex<const N: usize>([Option<PendLocator>; N]);

impl<const N: usize> RootIndex<N> {
    pub const fn new() -> Self {
        const {
            assert!(N > 0);
        }
        Self([None; N])
    }
}

impl<const N: usize> Default for RootIndex<N> {
    fn default() -> Self {
        Self::new()
    }
}

type Directory = (&'static DistributionGate, Generation);

struct State {
    // A usable publication distributes only while its directory remains.
    // Revocation closes lookup but keeps this position until retirement.
    publication: LocalPosition<Outcome<Infallible, Option<Directory>, ()>>,
    roots: Storage<Option<PendLocator>, 4>,
    // Sweep can remove a root before the pool returns its original record.
    active: usize,
    retained: usize,
    next: usize,
}

pub(in crate::basis) struct Root(TurnLock<State>);

impl Root {
    pub(in crate::basis) const fn new() -> Self {
        Self::with_index(Storage::Embedded([None; 4]))
    }

    pub(in crate::basis) const fn supplied<const N: usize>(
        roots: &'static mut RootIndex<N>,
    ) -> Self {
        Self::with_index(Storage::Supplied(&mut roots.0))
    }

    const fn with_index(roots: Storage<Option<PendLocator>, 4>) -> Self {
        Self(TurnLock::new(State {
            publication: LocalPosition {
                generation: None,
                state: Outcome::Vacant,
                audience: (),
            },
            roots,
            active: 0,
            retained: 0,
            next: 0,
        }))
    }

    pub(in crate::basis) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.0);
    }

    fn next_generation(&self, held: &mut TurnAccess<'_>) -> Result<Generation, Error> {
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        if !state.publication.state.is_vacant() {
            return Err(Error::Installed);
        }
        state
            .publication
            .next_generation()
            .ok_or(Error::IdentityExhausted)
    }

    pub(in crate::basis) fn check_capacity(
        &self,
        held: &mut TurnAccess<'_>,
        roots: usize,
    ) -> Result<(), Error> {
        self.next_generation(held)?;
        if held
            .access(&self.0)
            .expect("protected Root")
            .roots
            .as_ref()
            .len()
            < roots
        {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    /// The prospective identity is valid only for construction in this
    /// same held Turn. A failed constructor leaves the Root unpublished.
    pub(in crate::basis) fn candidate(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<RootRef, Error> {
        Ok(self.reference(self.next_generation(held)?))
    }

    pub(in crate::basis) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        gate: &'static DistributionGate,
        home: Generation,
    ) -> Result<RootRef, Error> {
        let generation = self.next_generation(held)?;
        let s = held.access(&self.0).expect("protected Root");
        s.publication
            .advance(generation, Outcome::Ready(Some((gate, home))));
        Ok(self.reference(generation))
    }

    fn reference(&'static self, generation: Generation) -> RootRef {
        RootRef(Location {
            storage: self,
            generation,
        })
    }

    /// The original publisher can restore the enclosing slot's namespace.
    /// Every actual use still checks this exact generation under protection.
    pub(in crate::basis) fn original(
        &'static self,
        generation: Generation,
        _: PublicationSeal,
    ) -> RootRef {
        self.reference(generation)
    }

    pub(in crate::basis) fn local(&self, original: RootRef) -> Option<Generation> {
        ptr::eq(self, original.0.storage).then_some(original.0.generation)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::basis) struct RootRef(Location<Root>);

impl RootRef {
    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.0.storage.plan(plan);
    }

    fn state<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let s = held.access(&self.0.storage.0).ok_or(Error::Protection)?;
        if s.publication.occupied_generation() != Some(self.0.generation) {
            return Err(Error::Receiver);
        }
        Ok(s)
    }

    pub(in crate::basis) fn check(
        self,
        held: &mut TurnAccess<'_>,
        distribute: bool,
    ) -> Result<(), Error> {
        let state = self.state(held)?;
        let directory = state.publication.state.ready().ok_or(Error::Revoked)?;
        // All effect-bearing positions remain jointly locked. An admitted
        // distribution precedes a concurrent Shut at this monotone read.
        if !distribute || directory.is_some_and(|(gate, home)| gate.admits(home)) {
            Ok(())
        } else {
            Err(Error::DistributionClosed)
        }
    }

    pub(in crate::basis) fn check_distribution(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.check(held, true)
    }

    pub(in crate::basis) fn usable(self) -> Result<bool, Error> {
        Ok(self.0.storage.0.acquire(|s| {
            s.publication.generation == Some(self.0.generation)
                && s.publication.state.ready().is_some()
        })?)
    }

    /// Include a domain's preflight and original receipt in a single funded grant.
    /// The free-position search examines at most the original RootIndex capacity,
    /// under the Root Turn. A larger supplied index explicitly increases this bound.
    pub(super) fn prepare_issue(self, held: &mut TurnAccess<'_>) -> Result<usize, Error> {
        self.check(held, true)?;
        let state = self.state(held)?;
        let index = state
            .roots
            .as_ref()
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        state.retained.checked_add(1).ok_or(Error::Capacity)?;
        Ok(index)
    }

    pub(super) fn check_founding(self, held: &mut TurnAccess<'_>, count: usize) {
        let state = self.state(held).expect("original founding Origin");
        assert!(
            matches!(state.publication.state, Outcome::Ready(Some(_)))
                && state.retained == 0
                && state.active == 0
        );
        assert!(count != 0 && count <= state.roots.as_ref().len());
    }

    /// The producer preflighted this exact entry before publication.
    pub(super) fn attach(self, held: &mut TurnAccess<'_>, root: PendLocator, index: usize) {
        let state = self.state(held).expect("protected Origin");
        assert!(state.roots.as_mut()[index].replace(root).is_none());
        state.active += 1;
        state.retained += 1;
    }

    pub(in crate::basis) fn seal(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if let Some(directory) = self.state(held)?.publication.state.ready_mut() {
            *directory = None;
        }
        Ok(())
    }

    pub(in crate::basis) fn revoke(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.state(held)?.publication.state = Outcome::Closing(());
        Ok(())
    }

    pub(in crate::basis) fn drained(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let s = self.state(held)?;
        Ok(matches!(s.publication.state, Outcome::Closing(())) && s.active == 0)
    }

    pub(in crate::basis) fn retire(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if !self.drained(held)? || self.state(held)?.retained != 0 {
            return Err(Error::References);
        }
        self.state(held)?.publication.state.finish_closing();
        Ok(())
    }

    pub(in crate::basis) fn check_reclaim(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.state(held).map(|_| ())
    }

    /// Retirement examines at most the original RootIndex capacity. Even
    /// after sweep removed the active entry, the exact record settles its
    /// retained contribution once; no new slot or index material is required.
    pub(in crate::basis) fn release_root(self, held: &mut TurnAccess<'_>, root: PendLocator) {
        let s = self.state(held).expect("protected Root");
        if let Some(entry) = s.roots.as_mut().iter_mut().find(|e| **e == Some(root)) {
            *entry = None;
            s.active -= 1;
        }
        s.retained = s.retained.checked_sub(1).expect("retained root");
    }

    /// Hand off one root or advance its existing bounded sweep. A stale
    /// candidate is harmless when another closer or its reclaimer wins.
    pub(in crate::basis) fn advance(self, mode: TurnMode) -> Result<Option<Sweep>, Error> {
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.plan(&mut plan);
        let candidate = plan.acquire(mode, |held| {
            let s = self.state(held)?;
            if !matches!(s.publication.state, Outcome::Closing(())) {
                return Err(Error::Protection);
            }
            if s.active == 0 {
                return Ok(None);
            }
            // Examine one prepaid position per step, even for a large supplied index.
            let pos = s.next;
            let roots = s.roots.as_ref();
            s.next = (pos + 1) % roots.len();
            Ok(roots[pos].map(|root| (pos, root)))
        })??;
        let Some((pos, root)) = candidate else {
            return Ok(None);
        };
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        match root.plan(&mut plan) {
            Ok(()) => {}
            Err(Error::Receiver) => return Ok(None),
            Err(error) => return Err(error),
        }
        let sweep = plan.acquire(mode, |held| {
            if self.state(held)?.roots.as_ref()[pos] != Some(root) {
                return Ok(None);
            }
            Ok::<_, Error>(Some(root.close_from_origin(held, self)?))
        })??;
        if let Some(sweep) = sweep {
            match sweep.advance(mode) {
                Ok(SweepProgress::Settled) => {
                    let mut plan = work.plan();
                    self.plan(&mut plan);
                    plan.acquire(mode, |held| {
                        let s = self.state(held)?;
                        if s.roots.as_ref()[pos] == Some(root) {
                            s.roots.as_mut()[pos] = None;
                            s.active -= 1;
                        }
                        Ok::<_, Error>(())
                    })??;
                }
                Ok(SweepProgress::AwaitUse) => return Ok(Some(sweep)),
                Ok(_) | Err(Error::Receiver) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/pend/root.rs"]
mod tests;
