//! Held authority and bounded external-grant discovery for a reusable Tick.

use core::num::NonZeroU64;

use super::{
    Tick, TickError, TickId,
    tick::{Level, Observations, Source},
};
use crate::{
    basis::pend::{self, BranchRevoker, DirectSlot, HoldingAccess},
    metal::sync::treaty::{TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnWorkspace},
};

mod index;
use index::GrantIndex;
pub use index::TickGrants;

/// Operations on the exact Tick named in a held Sign permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SignRights(u8);

impl SignRights {
    pub const LISTEN: Self = Self(1);
    pub const RAISE: Self = Self(2);
    pub const LOWER: Self = Self(4);
    pub const ALL: Self = Self(7);

    pub const fn contains(self, required: Self) -> bool {
        self.0 & required.0 == required.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Terms of one exact Pend. An operation must still resolve its installed
/// holding and full branch under the same Turns that protect the Tick.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SignPermit {
    tick: TickId,
    rights: SignRights,
}

impl SignPermit {
    pub fn tick(self) -> TickId {
        self.tick
    }

    pub fn rights(self) -> SignRights {
        self.rights
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GrantError {
    Tick(TickError),
    Pend(pend::Error),
    Rights,
}

impl From<TickError> for GrantError {
    fn from(error: TickError) -> Self {
        Self::Tick(error)
    }
}

impl From<pend::Error> for GrantError {
    fn from(error: pend::Error) -> Self {
        Self::Pend(error)
    }
}

impl From<TurnAcquireError> for GrantError {
    fn from(error: TurnAcquireError) -> Self {
        Self::Tick(error.into())
    }
}

#[derive(Clone, Copy)]
enum Instance {
    Vacant {
        previous: Option<NonZeroU64>,
    },
    Published {
        generation: NonZeroU64,
        level: Level,
    },
}

pub(super) struct Grants {
    instance: Instance,
    index: GrantIndex,
}

impl Grants {
    pub(super) fn generation(&self) -> NonZeroU64 {
        match self.instance {
            Instance::Vacant { previous } => previous.unwrap_or(NonZeroU64::MIN),
            Instance::Published { generation, .. } => generation,
        }
    }

    pub(super) fn level(&self) -> Result<Level, TickError> {
        match self.instance {
            Instance::Published { level, .. } => Ok(level),
            Instance::Vacant { .. } => Err(TickError::Gone),
        }
    }

    pub(super) fn level_mut(&mut self) -> Result<&mut Level, TickError> {
        match &mut self.instance {
            Instance::Published { level, .. } => Ok(level),
            Instance::Vacant { .. } => Err(TickError::Gone),
        }
    }

    fn next(&self) -> Result<NonZeroU64, TickError> {
        match self.instance {
            Instance::Published { .. } => Err(TickError::State),
            Instance::Vacant { previous: None } => Ok(NonZeroU64::MIN),
            Instance::Vacant {
                previous: Some(last),
            } => last.checked_add(1).ok_or(TickError::Capacity),
        }
    }
}

impl<Target: Copy + Eq, const N: usize> Observations<Target, N> {
    fn grants(&self) -> Result<&Grants, TickError> {
        match &self.source {
            Source::Managed(grants) => Ok(grants),
            Source::Trusted(_) => Err(TickError::Denied),
        }
    }

    fn grants_mut(&mut self) -> Result<&mut Grants, TickError> {
        match &mut self.source {
            Source::Managed(grants) => Ok(grants),
            Source::Trusted(_) => Err(TickError::Denied),
        }
    }

    fn check_instance(&self, id: TickId) -> Result<&Grants, TickError> {
        let grants = self.grants()?;
        if !matches!(grants.instance, Instance::Published { .. }) || self.identity() != id {
            return Err(TickError::Gone);
        }
        Ok(grants)
    }

    fn index_for(&mut self, id: TickId) -> Result<&mut GrantIndex, TickError> {
        self.check_instance(id)?;
        Ok(&mut self.grants_mut()?.index)
    }

    /// The caller resolved this permit from its precise holding and chain
    /// during the current protected transition.
    pub(crate) fn authorize(
        &self,
        permit: SignPermit,
        required: SignRights,
    ) -> Result<(), GrantError> {
        let grants = self.check_instance(permit.tick)?;
        if grants.level()? == Level::Shutting {
            return Err(TickError::Shutting.into());
        }
        if !permit.rights.contains(required) {
            return Err(GrantError::Rights);
        }
        Ok(())
    }
}

impl<const N: usize, Target: Copy + Eq> Tick<N, Target> {
    /// Supply reusable Tick storage and its prepaid, source-owned grant
    /// entries. The first external holding is published by `create_tick`.
    pub fn with_grants<const G: usize>(storage: &'static mut TickGrants<G>) -> Self {
        let mut state = Observations::new();
        state.source = Source::Managed(Grants {
            instance: Instance::Vacant { previous: None },
            index: storage.index(),
        });
        Self {
            state: TurnLock::new(state),
        }
    }

    /// Create a new Tick and publish its first exact grant and external
    /// holding together. Failed admission preserves the candidate generation.
    pub fn create_tick(
        &'static self,
        rights: SignRights,
        receiver: &'static DirectSlot<SignPermit>,
        mode: TurnMode,
    ) -> Result<(TickId, HoldingAccess<SignPermit>, BranchRevoker), GrantError> {
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.state).expect("Tick owner");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(&self.state).expect("Tick owner");
            let grants = state.grants()?;
            let generation = grants.next()?;
            if !grants.index.has_capacity() {
                return Err(TickError::Capacity.into());
            }
            let tick = state.identity_for(generation);
            let (holding, revoker) = receiver.publish(held, SignPermit { tick, rights })?;
            let state = held.access(&self.state).expect("Tick owner");
            let grants = state.grants_mut().expect("managed source");
            grants.index.track(holding);
            grants.instance = Instance::Published {
                generation,
                level: Level::Quiet,
            };
            Ok((tick, holding, revoker))
        })?
    }

    /// The caller resolved `original` from `source` and checked this exact
    /// Tick and the narrowed rights under the still-held Turn. It includes
    /// the original position, full branch and receiver's publication locks.
    /// A successful child owns its own discoverable lifetime entry.
    pub(crate) fn derive_held(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<SignPermit>,
        original: SignPermit,
        receiver: &'static DirectSlot<SignPermit>,
        rights: SignRights,
    ) -> Result<(HoldingAccess<SignPermit>, BranchRevoker), GrantError> {
        let state = held.access(&self.state).expect("Tick owner");
        if !state.grants()?.index.has_capacity() {
            return Err(TickError::Capacity.into());
        }
        let (holding, revoker) = receiver.derive(
            held,
            source,
            SignPermit {
                tick: original.tick,
                rights,
            },
        )?;
        held.access(&self.state)
            .expect("Tick owner")
            .grants_mut()
            .expect("managed source")
            .index
            .track(holding);
        Ok((holding, revoker))
    }

    /// Inspect at most `budget` external branches and return the number
    /// withdrawn. A live, busy or concurrently removed branch never pins the
    /// traversal cursor. Each subsequent call resumes from its latest probe.
    pub fn collect_grants(&self, id: TickId, budget: usize) -> Result<usize, GrantError> {
        let limit = self.state.acquire(|state| {
            Ok::<_, TickError>(budget.min(state.check_instance(id)?.index.len()))
        })??;
        self.collect_published(id, limit)
    }

    /// The dispatcher's periodic service checks for withdrawal even if a
    /// final Release or Revoke arrived without a wakeup. A collector started
    /// on a retired generation has no work on its replacement.
    #[cfg(limen_target)]
    pub(crate) fn service_grants(&self, budget: usize) -> Result<(), GrantError> {
        let published = self.state.acquire(|state| {
            let grants = state.grants().ok()?;
            match grants.instance {
                Instance::Published { .. } => {
                    Some((state.identity(), budget.min(grants.index.len())))
                }
                Instance::Vacant { .. } => None,
            }
        })?;
        let Some((id, limit)) = published else {
            return Ok(());
        };
        match self.collect_published(id, limit) {
            Ok(_) | Err(GrantError::Tick(TickError::Gone)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn collect_published(&self, id: TickId, limit: usize) -> Result<usize, GrantError> {
        let mut removed = 0;
        for _ in 0..limit {
            let candidate = self
                .state
                .acquire(|state| Ok::<_, TickError>(state.index_for(id)?.candidate()))??;
            let Some(original) = candidate else { break };
            if original.retains()? {
                continue;
            }
            // Zero holdings, closed ancestry and reclamation cannot reverse.
            // Revalidate both exact identities after returning to the Tick.
            removed += usize::from(self.state.acquire(|state| {
                let index = state.index_for(id)?;
                let removed = index.remove(original);
                if removed && index.is_empty() {
                    state.shut();
                }
                Ok::<_, TickError>(removed)
            })??);
        }
        Ok(removed)
    }

    /// Return the original Tick slot after its last external grant and every
    /// accepted wait, including a resolved wait awaiting machine leave, settle.
    pub fn retire_tick(&self, id: TickId) -> Result<(), GrantError> {
        self.state.acquire(|state| {
            let grants = state.check_instance(id)?;
            if grants.level()? != Level::Shutting || state.has_waits() {
                return Err(TickError::State.into());
            }
            let grants = state.grants_mut()?;
            debug_assert!(grants.index.is_empty());
            grants.instance = Instance::Vacant {
                previous: Some(id.generation()),
            };
            Ok(())
        })?
    }
}
