//! Stable authorization roots supplied by a publishing Cage object.
use crate::basis::pend::{
    BranchRevoker, DirectSlot, Error, HoldingAccess, PendLocator, Sweep, SweepProgress,
};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::ptr;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Vacant,
    Open,
    Sealed,
    Revoked,
}

/// Additional root capacity explicitly supplied for a publication.
pub struct ObjectRoots<const N: usize>([Option<PendLocator>; N]);

impl<const N: usize> ObjectRoots<N> {
    pub const fn new() -> Self {
        const {
            assert!(N > 0);
        }
        Self([None; N])
    }
}

impl<const N: usize> Default for ObjectRoots<N> {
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
    roots: Roots,
    active: usize,
    retained: usize,
    next: usize,
}

pub(super) struct OriginSlot(TurnLock<State>);

impl OriginSlot {
    pub(super) const fn new() -> Self {
        Self::with_index(Roots::Inline([None; 4]))
    }

    pub(super) const fn supplied<const N: usize>(roots: &'static mut ObjectRoots<N>) -> Self {
        Self::with_index(Roots::Supplied(&mut roots.0))
    }

    const fn with_index(roots: Roots) -> Self {
        Self(TurnLock::new(State {
            generation: None,
            phase: Phase::Vacant,
            roots,
            active: 0,
            retained: 0,
            next: 0,
        }))
    }

    pub(super) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.0);
    }

    pub(super) fn next_generation(&self, held: &mut TurnAccess<'_>) -> Result<Generation, Error> {
        let state = held.access(&self.0).ok_or(Error::Protection)?;
        if state.phase != Phase::Vacant {
            return Err(Error::Installed);
        }
        Generation::next(state.generation).ok_or(Error::Exhausted)
    }

    pub(super) fn check_capacity(
        &self,
        held: &mut TurnAccess<'_>,
        roots: usize,
    ) -> Result<(), Error> {
        self.next_generation(held)?;
        if held
            .access(&self.0)
            .expect("protected Origin")
            .roots
            .entries()
            .len()
            < roots
        {
            return Err(Error::Capacity);
        }
        Ok(())
    }

    pub(super) fn publish(&'static self, held: &mut TurnAccess<'_>) -> Result<Origin, Error> {
        let generation = self.next_generation(held)?;
        let s = held.access(&self.0).expect("protected Origin");
        s.generation = Some(generation);
        s.phase = Phase::Open;
        Ok(Origin {
            storage: self,
            generation,
        })
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis) struct Origin {
    storage: &'static OriginSlot,
    generation: Generation,
}

impl PartialEq for Origin {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.storage, other.storage) && self.generation == other.generation
    }
}
impl Eq for Origin {}

impl Origin {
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
        match self.state(held)?.phase {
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

    pub(in crate::basis) fn issue<P: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        receiver: &'static DirectSlot<P>,
        permit: P,
    ) -> Result<(HoldingAccess<P>, BranchRevoker), Error> {
        self.check(held, true)?;
        let state = self.state(held)?;
        let position = state
            .roots
            .entries()
            .iter()
            .position(Option::is_none)
            .ok_or(Error::Capacity)?;
        let retained = state.retained.checked_add(1).ok_or(Error::Capacity)?;
        let result = receiver.publish(held, permit)?;
        self.attach(held, result.0, position, retained);
        Ok(result)
    }

    /// The caller just published both this Origin and its first direct root
    /// under the same Turn, with no intervening issue.
    pub(in crate::basis) fn attach_first<P: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<P>,
    ) {
        self.attach_initial(held, holding, 0);
    }

    /// Each preflighted founding position is installed once under the publication Turn.
    pub(in crate::basis) fn attach_initial<P: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<P>,
        index: usize,
    ) {
        debug_assert_eq!(self.state(held).expect("fresh Origin").retained, index);
        self.attach(held, holding, index, index + 1);
    }

    fn attach<P: Copy + Send>(
        self,
        held: &mut TurnAccess<'_>,
        holding: HoldingAccess<P>,
        position: usize,
        retained: usize,
    ) {
        let root = holding.attach_origin(held, self);
        let state = self.state(held).expect("protected Origin");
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
        self.state(held)?.phase = Phase::Vacant;
        Ok(())
    }

    pub(in crate::basis) fn check_reclaim(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.state(held).map(|_| ())
    }

    pub(in crate::basis) fn release_root(self, held: &mut TurnAccess<'_>, root: PendLocator) {
        let s = self.state(held).expect("protected Origin");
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
        let mut plan = work.plan();
        self.plan(&mut plan);
        root.plan(&mut plan);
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
