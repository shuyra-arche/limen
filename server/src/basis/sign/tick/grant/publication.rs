//! Joint publication of a managed Tick, its Origin and its first external holding.
use super::{GrantError, Instance, Level, SignPermit, SignRights, Tick, TickError, TickId};

pub(in crate::basis) struct FoundingSeal(());
use crate::{
    basis::{
        cage::{Directory, ObjectSlot, Published},
        pend::{BranchRevoker, HoldingAccess, RootSupply},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

/// Retirement authority for the exact resident source. The original Cage
/// returns this value to the supplier after detaching the publication.
pub struct TickOwner<const N: usize> {
    source: &'static Tick<N>,
    id: TickId,
}

impl<const N: usize> TickOwner<N> {
    pub fn retire(&self) -> Result<(), GrantError> {
        self.source.retire_tick(self.id)
    }
}

pub struct TickPublication<const N: usize> {
    pub object: Published<TickOwner<N>>,
    pub id: TickId,
    pub holding: HoldingAccess<SignPermit>,
    pub revoker: BranchRevoker,
}

/// The supplier keeps the qualification for publishing the next vacant generation.
pub struct TickSupply<const N: usize>(pub(super) &'static Tick<N>);

impl<const N: usize> TickSupply<N> {
    pub fn source(&self) -> &'static Tick<N> {
        self.0
    }

    /// Publish one exact Tick in its original Cage. The directory, custody,
    /// Origin, grant index and first receiver commit under the same Turn.
    pub fn create_tick(
        &self,
        destination: Directory<'_>,
        slot: &'static ObjectSlot<TickOwner<N>>,
        rights: SignRights,
        supply: RootSupply<SignPermit>,
        mode: TurnMode,
    ) -> Result<TickPublication<N>, GrantError> {
        let source = self.source();
        // Managed directory and its authority, custody, Origin, Tick, receiver and pool.
        let mut work = TurnWorkspace::<7>::new();
        let mut plan = work.plan();
        slot.plan_publication(destination, &mut plan);
        let _ = plan.insert(&source.state);
        supply.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = held.access(&source.state).expect("Tick owner");
            let grants = state.grants()?;
            let generation = grants.next()?;
            if !grants.index.has_capacity() {
                return Err(TickError::Capacity.into());
            }
            let id = state.identity_for(generation);
            supply.preflight(held)?;
            let (object, (holding, revoker)) = slot.publish_group(
                destination,
                held,
                1,
                |_, _| Ok::<_, GrantError>(TickOwner { source, id }),
                |held, group, _, owner| {
                    let result = group.install(held, supply, SignPermit { tick: id, rights });
                    let grants = held
                        .access(&source.state)
                        .expect("Tick owner")
                        .grants_mut()
                        .expect("managed source");
                    grants.index.track(result.0);
                    grants.instance = Instance::Published {
                        generation,
                        level: Level::Quiet,
                    };
                    (owner, result)
                },
                FoundingSeal(()),
            )?;
            Ok(TickPublication {
                object,
                id,
                holding,
                revoker,
            })
        })?
    }
}
