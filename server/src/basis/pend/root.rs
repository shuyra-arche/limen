//! Stable authorization roots supplied by a publishing Cage object.
use super::{Error, HoldingAccess, PendLocator, Sweep, SweepProgress};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::{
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Vacant,
    Open,
    Sealed,
    Revoked,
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

enum Roots {
    Inline([Option<PendLocator>; 4]),
    Supplied(&'static mut [Option<PendLocator>]),
}

impl Roots {
    fn entries(&mut self) -> &mut [Option<PendLocator>] {
        match self {
            Self::Inline(roots) => roots,
            Self::Supplied(roots) => roots,
        }
    }
}

struct State {
    generation: Option<Generation>,
    phase: Phase,
    directory: Option<(&'static DistributionGate, Generation)>,
    roots: Roots,
    active: usize,
    retained: usize,
    next: usize,
}

pub(in crate::basis) struct Root(TurnLock<State>);

impl Root {
    pub(in crate::basis) const fn new() -> Self {
        Self::with_index(Roots::Inline([None; 4]))
    }

    pub(in crate::basis) const fn supplied<const N: usize>(
        roots: &'static mut RootIndex<N>,
    ) -> Self {
        Self::with_index(Roots::Supplied(&mut roots.0))
    }

    const fn with_index(roots: Roots) -> Self {
        Self(TurnLock::new(State {
            generation: None,
            phase: Phase::Vacant,
            directory: None,
            roots,
            active: 0,
            retained: 0,
            next: 0,
        }))
    }

    pub(in crate::basis) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.0);
    }

    fn next_generation(&self, held: &mut TurnAccess<'_>) -> Result<Generation, Error> {
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        if state.phase != Phase::Vacant {
            return Err(Error::Installed);
        }
        Generation::next(state.generation).ok_or(Error::IdentityExhausted)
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
            .entries()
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
        Ok(RootRef {
            storage: self,
            generation: self.next_generation(held)?,
        })
    }

    pub(in crate::basis) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        gate: &'static DistributionGate,
        home: Generation,
    ) -> Result<RootRef, Error> {
        let generation = self.next_generation(held)?;
        let s = held.access(&self.0).expect("protected Root");
        s.generation = Some(generation);
        s.phase = Phase::Open;
        s.directory = Some((gate, home));
        Ok(RootRef {
            storage: self,
            generation,
        })
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct RootRef {
    storage: &'static Root,
    generation: Generation,
}

impl PartialEq for RootRef {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.storage, other.storage) && self.generation == other.generation
    }
}
impl Eq for RootRef {}

impl RootRef {
    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.storage.plan(plan);
    }

    fn state<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut State, Error> {
        let s = held.access(&self.storage.0).ok_or(Error::Protection)?;
        if s.generation != Some(self.generation) || s.phase == Phase::Vacant {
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
        match state.phase {
            Phase::Open if distribute => {
                // All effect-bearing positions remain jointly locked. An admitted
                // distribution precedes a concurrent Shut at this monotone read.
                let (gate, home) = state.directory.expect("published Root");
                if gate.admits(home) {
                    Ok(())
                } else {
                    Err(Error::DistributionClosed)
                }
            }
            Phase::Open => Ok(()),
            Phase::Sealed if !distribute => Ok(()),
            Phase::Sealed => Err(Error::DistributionClosed),
            _ => Err(Error::Revoked),
        }
    }

    pub(in crate::basis) fn check_distribution(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        self.check(held, true)
    }

    pub(in crate::basis) fn usable(self) -> Result<bool, Error> {
        Ok(self.storage.0.acquire(|s| {
            s.generation == Some(self.generation) && matches!(s.phase, Phase::Open | Phase::Sealed)
        })?)
    }

    /// Include a domain's preflight and original receipt in a single funded grant.
    /// The free-position search examines at most the original RootIndex capacity,
    /// under the Root Turn. A larger supplied index explicitly increases this bound.
    pub(super) fn issue_with<P: Copy + Send + Sync + 'static, R, E: From<Error>>(
        self,
        held: &mut TurnAccess<'_>,
        install: impl FnOnce(&mut TurnAccess<'_>) -> Result<(HoldingAccess<P>, R), E>,
    ) -> Result<R, E> {
        self.check(held, true)?;
        let state = self.state(held)?;
        let index = state
            .roots
            .entries()
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let retained = state.retained.checked_add(1).ok_or(Error::Capacity)?;
        let (holding, result) = install(held)?;
        self.attach(held, holding, index, retained);
        Ok(result)
    }

    pub(super) fn check_founding(self, held: &mut TurnAccess<'_>, count: usize) {
        let state = self.state(held).expect("original founding Origin");
        assert!(state.phase == Phase::Open && state.retained == 0 && state.active == 0);
        assert!(count != 0 && count <= state.roots.entries().len());
    }

    /// Each preflighted founding position is installed once under the publication Turn.
    pub(super) fn attach_initial<P: Copy + Send + Sync>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<P>,
        index: usize,
    ) {
        let state = self.state(held).expect("fresh Root");
        assert_eq!(state.retained, index);
        assert!(state.roots.entries()[index].is_none());
        self.attach(held, holding, index, index + 1);
    }

    fn attach<P: Copy + Send + Sync>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<P>,
        position: usize,
        retained: usize,
    ) {
        let root = holding.original_root(held, self);
        let state = self.state(held).expect("protected Root");
        state.roots.entries()[position] = Some(root);
        state.active += 1;
        state.retained = retained;
    }

    pub(in crate::basis) fn seal(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let s = self.state(held)?;
        if s.phase == Phase::Open {
            s.phase = Phase::Sealed;
        }
        Ok(())
    }

    pub(in crate::basis) fn revoke(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.state(held)?.phase = Phase::Revoked;
        Ok(())
    }

    pub(in crate::basis) fn drained(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let s = self.state(held)?;
        Ok(s.phase == Phase::Revoked && s.active == 0)
    }

    pub(in crate::basis) fn retire(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if !self.drained(held)? || self.state(held)?.retained != 0 {
            return Err(Error::References);
        }
        let state = self.state(held)?;
        state.phase = Phase::Vacant;
        state.directory = None;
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
        if let Some(entry) = s.roots.entries().iter_mut().find(|e| **e == Some(root)) {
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
            if s.phase != Phase::Revoked {
                return Err(Error::Protection);
            }
            if s.active == 0 {
                return Ok(None);
            }
            // Examine one prepaid position per step, even for a large supplied index.
            let pos = s.next;
            let roots = s.roots.entries();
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
            if self.state(held)?.roots.entries()[pos] != Some(root) {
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
                        if s.roots.entries()[pos] == Some(root) {
                            s.roots.entries()[pos] = None;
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
