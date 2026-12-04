//! Private source preparation and exact accepted registration.

use crate::{
    basis::{
        copy::{CopyWaits, Queue, QueueId},
        nest::mapping::projection::ProjectionAdmission,
        pend::{self, PreparedUse, Registration, ShutBranch, ShutObservation, UseTarget},
        room::Occupancy,
        sign::{Member, ObservationId, ObservationOwner, Tick, Tocks, WaitOutcome},
        unit::{Observation, UnitId},
    },
    metal::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};

use super::{CopyInterest, Error, Source, UnitPool, memory};

/// A private reservation, consumed either by publication or by rollback.
pub(in crate::cross::execution::multiple) enum Prepared<
    const T: usize,
    const Q: usize,
    const W: usize,
> {
    Tick {
        tick: &'static Tick<T, Occupancy>,
        local: ObservationId,
    },
    Copy {
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        interest: CopyInterest,
        local: ObservationId,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
        slot: Slot,
    },
    Pend(ShutBranch),
    Memory(memory::Source),
}

/// An accepted source registration. Each variant carries only the identity
/// required by that source's own settlement; no private reservation remains.
#[derive(Clone, Copy)]
pub(in crate::cross::execution::multiple) enum Link<
    const T: usize,
    const Q: usize,
    const W: usize,
> {
    Tick {
        tick: &'static Tick<T, Occupancy>,
        local: ObservationId,
    },
    Copy {
        queue: &'static Queue<Q>,
        id: QueueId,
        waits: &'static CopyWaits<W, Occupancy>,
        interest: CopyInterest,
        local: ObservationId,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
        slot: Slot,
    },
    Pend {
        branch: ShutBranch,
        observation: ShutObservation,
    },
    Memory {
        source: memory::Source,
        grant: Option<Registration>,
    },
}

impl<const T: usize, const Q: usize, const W: usize> Source<T, Q, W> {
    pub(in crate::cross::execution::multiple) fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        member: Member,
    ) -> Result<Prepared<T, Q, W>, Error> {
        Ok(match *self {
            Self::Tick(tick) => {
                let state = held.access(&tick.state).expect("Tick");
                let id = ObservationOwner::Tick(state.identity());
                Prepared::Tick {
                    tick,
                    local: state.tocks.link(id, member)?,
                }
            }
            Self::Copy {
                queue,
                id,
                waits,
                interest,
            } => {
                queue.check_observation(held, id, waits.owner())?;
                let local = held
                    .access(&waits.tocks)
                    .expect("Copy observation owner")
                    .link(waits.identity(id), member)?;
                queue.retain_observation(held, id, waits.owner());
                Prepared::Copy {
                    queue,
                    id,
                    waits,
                    interest,
                    local,
                }
            }
            // The pool Turn protects this vacant position until Arm commits.
            Self::Unit { units, unit } => Prepared::Unit {
                units,
                unit,
                slot: held
                    .access(&units.state)
                    .expect("Unit")
                    .prepare_observation(unit)?,
            },
            Self::Pend(branch) => {
                match branch.check_registration(held) {
                    Ok(()) => {}
                    Err(pend::Error::References) => return Err(Error::Capacity),
                    Err(error) => return Err(error.into()),
                }
                Prepared::Pend(branch)
            }
            Self::Memory(source) => {
                source.retain(held)?;
                Prepared::Memory(source)
            }
        })
    }
}

impl<const T: usize, const Q: usize, const W: usize> Prepared<T, Q, W> {
    pub(super) fn use_target(
        &self,
        held: &mut TurnAccess<'_>,
        tock_use: UseTarget,
    ) -> UseTarget {
        match self {
            Self::Tick { tick, local } => held
                .access(&tick.state)
                .expect("Tick")
                .tocks
                .use_target(*local),
            Self::Copy { waits, local, .. } => held
                .access(&waits.tocks)
                .expect("Copy")
                .use_target(*local),
            Self::Unit { .. } | Self::Pend(_) | Self::Memory(_) => tock_use,
        }
    }

    pub(in crate::cross::execution::multiple) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        member: Member,
        grant: Option<PreparedUse>,
    ) -> Link<T, Q, W> {
        let grant = grant.map(|grant| grant.publish(held));
        match self {
            Self::Tick { tick, local } => {
                bind(
                    &mut held.access(&tick.state).expect("Tick").tocks,
                    local,
                    member,
                    grant,
                );
                Link::Tick { tick, local }
            }
            Self::Copy {
                queue,
                id,
                waits,
                interest,
                local,
            } => {
                bind(
                    held.access(&waits.tocks).expect("Copy"),
                    local,
                    member,
                    grant,
                );
                Link::Copy {
                    queue,
                    id,
                    waits,
                    interest,
                    local,
                }
            }
            Self::Unit { units, unit, slot } => {
                held.access(&units.state).expect("Unit").install_observation(
                    unit,
                    slot,
                    Observation {
                        member,
                        grant: grant.expect("original INSPECT use"),
                    },
                );
                Link::Unit { units, unit, slot }
            }
            Self::Pend(branch) => Link::Pend {
                branch,
                observation: branch.register(held, grant.expect("original Shut observation use")),
            },
            Self::Memory(source) => Link::Memory { source, grant },
        }
    }

    pub(in crate::cross::execution::multiple) fn rollback(
        self,
        held: &mut TurnAccess<'_>,
        member: Member,
    ) {
        match self {
            Self::Tick { tick, local } => held
                .access(&tick.state)
                .expect("Tick")
                .tocks
                .unlink(local, member, false),
            Self::Copy {
                queue,
                id,
                waits,
                local,
                ..
            } => {
                held.access(&waits.tocks)
                    .expect("Copy")
                    .unlink(local, member, false);
                queue.release_observation(held, id, waits.owner());
            }
            Self::Unit { .. } | Self::Pend(_) => {}
            Self::Memory(source) => source.release(held),
        }
    }
}

impl<const T: usize, const Q: usize, const W: usize> Link<T, Q, W> {
    fn source(self) -> Source<T, Q, W> {
        match self {
            Self::Tick { tick, .. } => Source::Tick(tick),
            Self::Copy {
                queue,
                id,
                waits,
                interest,
                ..
            } => Source::Copy {
                queue,
                id,
                waits,
                interest,
            },
            Self::Unit { units, unit, .. } => Source::Unit { units, unit },
            Self::Pend { branch, .. } => Source::Pend(branch),
            Self::Memory { source, .. } => Source::Memory(source),
        }
    }

    pub(in crate::cross::execution::multiple) fn same(&self, other: &Self) -> bool {
        if !self.source().same(&other.source()) {
            return false;
        }
        match (self, other) {
            (Self::Tick { local: a, .. }, Self::Tick { local: b, .. })
            | (Self::Copy { local: a, .. }, Self::Copy { local: b, .. }) => a == b,
            (Self::Unit { slot: a, .. }, Self::Unit { slot: b, .. }) => a == b,
            (
                Self::Pend { observation: a, .. },
                Self::Pend { observation: b, .. },
            ) => a == b,
            (Self::Memory { grant: a, .. }, Self::Memory { grant: b, .. }) => a == b,
            _ => false,
        }
    }

    pub(in crate::cross::execution::multiple) fn plan(&self, plan: &mut TurnPlan<'_, '_>) {
        self.source().plan(plan);
    }

    pub(in crate::cross::execution::multiple) fn probe(
        &self,
        plan: &mut TurnPlan<'_, '_>,
        projection: &mut Option<ProjectionAdmission>,
    ) -> Result<(), Error> {
        self.source().probe(plan, projection)
    }

    pub(in crate::cross::execution::multiple) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        match self {
            Self::Memory { source, .. } => source.poll(held, probe),
            _ => self.source().condition(held, probe),
        }
    }

    pub(in crate::cross::execution::multiple) fn locate(
        &self,
        member: Member,
    ) -> Result<Option<Registration>, Error> {
        Ok(match *self {
            Self::Tick { tick, local } => tick
                .state
                .acquire(|state| state.tocks.linked_grant(local, member))??,
            Self::Copy { waits, local, .. } => waits
                .tocks
                .acquire(|state| state.linked_grant(local, member))??,
            Self::Unit { units, unit, slot } => Some(
                units
                    .state
                    .acquire(|pool| pool.unit_observation(unit, slot, member))??
                    .grant,
            ),
            Self::Pend { observation, .. } => Some(observation.grant()),
            Self::Memory { grant, .. } => grant,
        })
    }

    pub(in crate::cross::execution::multiple) fn check(
        &self,
        held: &mut TurnAccess<'_>,
        member: Member,
        grant: Option<Registration>,
    ) -> Result<(), Error> {
        let exact = match *self {
            Self::Tick { tick, local } => held
                .access(&tick.state)
                .expect("Tick")
                .tocks
                .linked_grant(local, member)?,
            Self::Copy { waits, local, .. } => held
                .access(&waits.tocks)
                .expect("Copy")
                .linked_grant(local, member)?,
            Self::Unit { units, unit, slot } => Some(
                held.access(&units.state)
                    .expect("Unit")
                    .unit_observation(unit, slot, member)?
                    .grant,
            ),
            Self::Pend {
                branch,
                observation,
            } => {
                observation.check(held, branch)?;
                Some(observation.grant())
            }
            Self::Memory { grant, .. } => grant,
        };
        if exact != grant {
            return Err(Error::Gone);
        }
        Ok(())
    }

    pub(in crate::cross::execution::multiple) fn retire(
        self,
        held: &mut TurnAccess<'_>,
        member: Member,
        grant: Option<Registration>,
    ) {
        if let Self::Pend { observation, .. } = self {
            observation.retire(held).expect("original Shut observation");
            return;
        }
        if let Some(grant) = grant {
            grant.unregister(held).expect("original linked branch");
        }
        match self {
            Self::Tick { tick, local } => held
                .access(&tick.state)
                .expect("Tick")
                .tocks
                .unlink(local, member, true),
            Self::Copy {
                queue,
                id,
                waits,
                local,
                ..
            } => {
                held.access(&waits.tocks)
                    .expect("Copy")
                    .unlink(local, member, true);
                queue.release_observation(held, id, waits.owner());
            }
            Self::Unit { units, unit, slot } => {
                held.access(&units.state).expect("Unit").remove_observation(
                    unit,
                    slot,
                    Observation {
                        member,
                        grant: grant.expect("original INSPECT use"),
                    },
                )
            }
            Self::Memory { source, .. } => source.release(held),
            Self::Pend { .. } => unreachable!("settled Pend observation"),
        }
    }
}

fn bind<const N: usize>(
    local: &mut Tocks<Occupancy, N>,
    id: ObservationId,
    member: Member,
    grant: Option<Registration>,
) {
    if let Some(grant) = grant {
        local.bind_link(id, member, grant);
    }
}
