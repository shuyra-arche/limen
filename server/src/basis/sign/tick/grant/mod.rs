//! Held authority and bounded external-grant discovery for a reusable Tick.

use crate::basis::pend::Derivation;
use core::{mem::MaybeUninit, num::NonZeroU64};

/// Only this authority owner can construct a checked child admission.
pub(in crate::basis) struct DeriveSeal(());

use super::{Level, LocalTable, Member, RegistrationId, Source, State, Tick, TickError, TickId};
use crate::{
    basis::pend::{self, BranchRevoker, HoldingAccess, HoldingSlot, PendPool},
    utils::sync::treaty::{TurnAccess, TurnAcquireError, TurnLock},
};

mod index;
mod publication;
use index::Grant;
pub use index::TickGrants;
pub(in crate::basis) use publication::FoundingSeal;
pub use publication::{TickOwner, TickPublication, TickSupply};

/// Operations on the exact Tick named in a held Sign permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SignRights(u8);

impl SignRights {
    pub const LISTEN: Self = Self(1);
    pub const RAISE: Self = Self(2);
    pub const LOWER: Self = Self(4);
    pub const ALL: Self = Self(7);

    pub const fn contains(self, right: Self) -> bool {
        self.covers(right)
    }

    pub const fn covers(self, required: Self) -> bool {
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
    Cage(crate::basis::cage::Error),
    Rights,
}

impl From<crate::basis::cage::Error> for GrantError {
    fn from(error: crate::basis::cage::Error) -> Self {
        Self::Cage(error)
    }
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
    index: crate::utils::index::slots::Ordered<Grant>,
    after: Option<pend::PendId>,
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
            } => last.checked_add(1).ok_or(TickError::IdentityExhausted),
        }
    }
}

impl<const N: usize> State<N> {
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

    fn grants_for(&mut self, id: TickId) -> Result<&mut Grants, TickError> {
        self.check_instance(id)?;
        self.grants_mut()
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
        if !permit.rights.covers(required) {
            return Err(GrantError::Rights);
        }
        Ok(())
    }
}

impl<const N: usize> Tick<N> {
    /// Supply reusable Tick storage and its prepaid, source-owned grant
    /// entries. The first external holding is published by `create_tick`.
    pub fn with_grants<const G: usize>(
        position: &'static mut MaybeUninit<Self>,
        storage: &'static mut TickGrants<G>,
    ) -> TickSupply<N> {
        let mut state = State::new();
        state.source = Source::Managed(Grants {
            instance: Instance::Vacant { previous: None },
            index: storage.indexed(),
            after: None,
        });
        TickSupply(position.write(Self {
            state: TurnLock::new(state),
        }))
    }

    /// Resolve the exact live parent, Tick and requested rights here, under
    /// the joint Turn. Cross cannot provide a previously resolved Permit.
    /// A successful child owns its own discoverable lifetime entry.
    pub(crate) fn derive_held(
        &self,
        held: &mut TurnAccess<'_>,
        source: HoldingAccess<SignPermit>,
        pool: &'static PendPool<SignPermit>,
        receiver: &'static HoldingSlot<SignPermit>,
        rights: SignRights,
    ) -> Result<(HoldingAccess<SignPermit>, BranchRevoker), GrantError> {
        let original = source.resolve(held)?;
        let state = held.access(&self.state).expect("Tick owner");
        state.authorize(original, rights)?;
        if state.grants()?.index.records().vacant().is_none() {
            return Err(TickError::Capacity.into());
        }
        let proof = Derivation::new(
            held,
            source,
            SignPermit {
                tick: original.tick,
                rights,
            },
            DeriveSeal(()),
            |held, holding| {
                held.access(&self.state)
                    .expect("Tick owner")
                    .grants_mut()
                    .expect("managed source")
                    .track(holding);
            },
        );
        Ok(proof.commit(pool, receiver)?)
    }

    /// Inspect at most `budget` external branches and return the number
    /// withdrawn. A live, busy or concurrently removed branch never pins the
    /// traversal cursor. Each subsequent call resumes from its latest probe.
    pub fn collect_grants(&self, id: TickId, budget: usize) -> Result<usize, GrantError> {
        let limit = self.state.acquire(|state| {
            Ok::<_, TickError>(budget.min(state.check_instance(id)?.index.records().len()))
        })??;
        self.collect_published(id, limit)
    }

    /// A wait service must name its accepted registration, not whatever
    /// Tick happens to occupy the resident address when service runs.
    pub(crate) fn service_grants(
        &self,
        local: RegistrationId,
        member: Member,
        budget: usize,
    ) -> Result<(), GrantError> {
        let published = self.state.acquire(|state| {
            state
                .links
                .linked_grant(local, member)
                .map_err(|_| TickError::Gone)?;
            let Ok(grants) = state.grants() else {
                return Ok(None);
            };
            Ok::<_, TickError>(match grants.instance {
                Instance::Published { .. } => {
                    Some((state.identity(), budget.min(grants.index.records().len())))
                }
                Instance::Vacant { .. } => None,
            })
        })??;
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
                .acquire(|state| Ok::<_, TickError>(state.grants_for(id)?.candidate()))??;
            let Some(original) = candidate else { break };
            if original.retains()? {
                continue;
            }
            // Zero holdings, closed ancestry and reclamation cannot reverse.
            // Revalidate both exact identities after returning to the Tick.
            removed += usize::from(self.state.acquire(|state| {
                let grants = state.grants_for(id)?;
                let removed = grants.remove(original);
                if removed && grants.index.records().is_empty() {
                    state.shut();
                }
                Ok::<_, TickError>(removed)
            })??);
        }
        Ok(removed)
    }

    /// Return the original Tick slot after its last external grant and every
    /// accepted wait, including a resolved wait awaiting machine leave, settle.
    fn retire_tick(&self, id: TickId) -> Result<(), GrantError> {
        self.state.acquire(|state| {
            let grants = state.check_instance(id)?;
            if grants.level()? != Level::Shutting || state.has_waits() {
                return Err(TickError::State.into());
            }
            let grants = state.grants_mut()?;
            debug_assert!(grants.index.records().is_empty());
            grants.instance = Instance::Vacant {
                previous: Some(id.generation()),
            };
            Ok(())
        })?
    }
}

#[cfg(test)]
#[path = "../../../../../tests/basis/sign/grant.rs"]
mod tests;
