//! Private source preparation and exact accepted registration.

use crate::{
    basis::{
        copy::QueueId,
        nest::projection::ProjectionAdmission,
        pend::{
            self, PreparedShutObservation, PreparedUse, RegisteredUse, Registration,
            ShutObservation, ShutObservationLocator, UseTarget,
        },
        sign::{Member, RegistrationId, WaitOutcome},
        unit::{Observation, ObservationLocator, UnitId},
    },
    metal::{
        identity::treaty::Slot,
        sync::treaty::{TurnAccess, TurnPlan},
    },
};

use super::{
    CopyInterest, Error, FlatReceipt, NestCondition, QueueRegistrations, QueueSource, Source,
    TickSource, UnitPool,
};

/// A private reservation, consumed either by publication or by rollback.
pub(in crate::cross::execution::wait) enum Prepared {
    Tick {
        tick: &'static dyn TickSource,
        local: RegistrationId,
    },
    Copy {
        queue: &'static dyn QueueSource,
        id: QueueId,
        waits: &'static dyn QueueRegistrations,
        interest: CopyInterest,
        local: RegistrationId,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
        slot: Slot,
    },
    Pend(PreparedShutObservation),
    Nest(NestCondition),
    Flat(FlatReceipt),
    Cell(crate::basis::cell::MaintenanceObservation),
}

/// The same source route carries an actual accepted observation in the
/// roster, or its non-retaining locator during discovery.
#[derive(Clone, Copy)]
pub(in crate::cross::execution::wait) enum Route<Pend, Grant> {
    Tick {
        tick: &'static dyn TickSource,
        local: RegistrationId,
    },
    Copy {
        queue: &'static dyn QueueSource,
        id: QueueId,
        waits: &'static dyn QueueRegistrations,
        interest: CopyInterest,
        local: RegistrationId,
    },
    Unit {
        units: &'static UnitPool,
        unit: UnitId,
        slot: Slot,
    },
    Pend(Pend),
    Nest {
        source: NestCondition,
        grant: Grant,
    },
    Flat(FlatReceipt),
    Cell(crate::basis::cell::MaintenanceObservation),
}

/// The original route owns any actual source retention.
pub(in crate::cross::execution::wait) type Link = Route<ShutObservation, RegisteredUse>;

/// A discovery copy cannot retire the original route.
pub(in crate::cross::execution::wait) type LinkLocator =
    Route<ShutObservationLocator, Registration>;

impl Source {
    pub(in crate::cross::execution::wait) fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        member: Member,
    ) -> Result<Prepared, Error> {
        Ok(match *self {
            Self::Tick(tick) => Prepared::Tick {
                tick,
                local: tick.reserve(held, member)?,
            },
            Self::Copy {
                queue,
                id,
                waits,
                interest,
            } => {
                queue.check(held, id, waits.owner())?;
                let local = waits.reserve(held, id, member)?;
                queue.retain(held, id, waits.owner());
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
            Self::Pend(branch) => match branch.prepare_registration(held) {
                Ok(prepared) => Prepared::Pend(prepared),
                Err(pend::Error::References) => return Err(Error::Capacity),
                Err(error) => return Err(error.into()),
            },
            Self::Nest(source) => {
                source.retain(held)?;
                Prepared::Nest(source)
            }
            Self::Flat(receipt) => {
                receipt.retain(held)?;
                Prepared::Flat(receipt)
            }
            Self::Cell(observation) => Prepared::Cell(observation),
        })
    }
}

impl Prepared {
    pub(super) fn use_target(&self, held: &mut TurnAccess<'_>, tock_use: UseTarget) -> UseTarget {
        match self {
            Self::Tick { tick, local } => tick.local(held).use_target(*local),
            Self::Copy { waits, local, .. } => waits.local(held).use_target(*local),
            Self::Unit { .. } | Self::Pend(_) | Self::Nest(_) | Self::Flat(_) | Self::Cell(_) => {
                tock_use
            }
        }
    }

    pub(in crate::cross::execution::wait) fn publish(
        self,
        held: &mut TurnAccess<'_>,
        member: Member,
        grant: Option<PreparedUse>,
    ) -> Link {
        let grant = grant.map(|grant| grant.publish(held));
        match self {
            Self::Tick { tick, local } => {
                tick.local(held).publish(local, member, grant);
                Link::Tick { tick, local }
            }
            Self::Copy {
                queue,
                id,
                waits,
                interest,
                local,
            } => {
                waits.local(held).publish(local, member, grant);
                Link::Copy {
                    queue,
                    id,
                    waits,
                    interest,
                    local,
                }
            }
            Self::Unit { units, unit, slot } => {
                held.access(&units.state)
                    .expect("Unit")
                    .install_observation(
                        unit,
                        slot,
                        Observation {
                            member,
                            grant: grant.expect("original INSPECT use"),
                        },
                    );
                Link::Unit { units, unit, slot }
            }
            Self::Pend(prepared) => {
                Link::Pend(prepared.publish(grant.expect("original Shut observation use")))
            }
            Self::Nest(source) => Link::Nest {
                source,
                grant: grant.expect("original Context INSPECT use"),
            },
            Self::Flat(receipt) => Link::Flat(receipt),
            Self::Cell(observation) => Link::Cell(observation),
        }
    }

    pub(in crate::cross::execution::wait) fn rollback(
        self,
        held: &mut TurnAccess<'_>,
        member: Member,
    ) {
        match self {
            Self::Tick { tick, local } => tick.local(held).rollback(local, member),
            Self::Copy {
                queue,
                id,
                waits,
                local,
                ..
            } => {
                waits.local(held).rollback(local, member);
                queue.release(held, id, waits.owner());
            }
            Self::Unit { .. } | Self::Pend(_) => {}
            Self::Nest(source) => source.release(held),
            Self::Flat(receipt) => receipt.release(held),
            Self::Cell(_) => {}
        }
    }
}

impl Route<ShutObservation, RegisteredUse> {
    pub(in crate::cross::execution::wait) fn locator(&self) -> LinkLocator {
        match self {
            Self::Tick { tick, local } => Route::Tick {
                tick: *tick,
                local: *local,
            },
            Self::Copy {
                queue,
                id,
                waits,
                interest,
                local,
            } => Route::Copy {
                queue: *queue,
                id: *id,
                waits: *waits,
                interest: *interest,
                local: *local,
            },
            Self::Unit { units, unit, slot } => Route::Unit {
                units,
                unit: *unit,
                slot: *slot,
            },
            Self::Pend(observation) => Route::Pend(observation.locator()),
            Self::Nest { source, grant } => Route::Nest {
                source: *source,
                grant: grant.locator(),
            },
            Self::Flat(receipt) => Route::Flat(*receipt),
            Self::Cell(observation) => Route::Cell(*observation),
        }
    }
}

impl Route<ShutObservationLocator, Registration> {
    pub(in crate::cross::execution::wait) fn service(&self, member: Member) -> Result<(), Error> {
        match self {
            Self::Tick { tick, local } => tick.service(*local, member)?,
            Self::Copy { queue, id, .. } => queue.service(*id)?,
            _ => {}
        }
        Ok(())
    }

    fn source(self) -> Source {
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
            Self::Pend(observation) => Source::Pend(observation.branch()),
            Self::Nest { source, .. } => Source::Nest(source),
            Self::Flat(receipt) => Source::Flat(receipt),
            Self::Cell(observation) => Source::Cell(observation),
        }
    }

    pub(in crate::cross::execution::wait) fn retains_single_departure(&self) -> bool {
        matches!(
            self,
            Self::Tick { .. }
                | Self::Copy {
                    interest: CopyInterest::Pull,
                    ..
                }
        )
    }

    pub(in crate::cross::execution::wait) fn same(&self, other: &Self) -> bool {
        if !self.source().same(&other.source()) {
            return false;
        }
        match (self, other) {
            (Self::Tick { local: a, .. }, Self::Tick { local: b, .. })
            | (Self::Copy { local: a, .. }, Self::Copy { local: b, .. }) => a == b,
            (Self::Unit { slot: a, .. }, Self::Unit { slot: b, .. }) => a == b,
            (Self::Pend(a), Self::Pend(b)) => a == b,
            (Self::Nest { grant: a, .. }, Self::Nest { grant: b, .. }) => a == b,
            (Self::Flat(_), Self::Flat(_)) | (Self::Cell(_), Self::Cell(_)) => true,
            _ => false,
        }
    }

    pub(in crate::cross::execution::wait) fn plan(
        &self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.source().plan(plan)
    }

    pub(in crate::cross::execution::wait) fn probe(
        &self,
        plan: &mut TurnPlan<'_, '_>,
        projection: &mut Option<ProjectionAdmission>,
    ) -> Result<(), Error> {
        self.source().probe(plan, projection)
    }

    pub(in crate::cross::execution::wait) fn condition(
        &self,
        held: &mut TurnAccess<'_>,
        probe: Option<&ProjectionAdmission>,
    ) -> Result<Option<WaitOutcome>, Error> {
        match self {
            Self::Nest { source, .. } => source.poll(held, probe),
            Self::Flat(receipt) => receipt.poll(held),
            _ => self.source().condition(held, probe),
        }
    }

    pub(in crate::cross::execution::wait) fn locate(
        &self,
        member: Member,
    ) -> Result<Option<Registration>, Error> {
        Ok(match *self {
            Self::Tick { tick, local } => tick.locate(local, member)?,
            Self::Copy { waits, local, .. } => waits.locate(local, member)?,
            Self::Unit { units, unit, slot } => Some(
                units
                    .state
                    .acquire(|pool| pool.unit_observation(unit, slot, member))??
                    .grant,
            ),
            Self::Pend(observation) => Some(observation.grant()),
            Self::Nest { grant, .. } => Some(grant),
            Self::Flat(_) | Self::Cell(_) => None,
        })
    }

    pub(in crate::cross::execution::wait) fn check(
        &self,
        held: &mut TurnAccess<'_>,
        member: Member,
        grant: Option<Registration>,
        tock_use: UseTarget,
    ) -> Result<(), Error> {
        let exact = match *self {
            Self::Tick { tick, local } => tick.local(held).linked_grant(local, member)?,
            Self::Copy { waits, local, .. } => waits.local(held).linked_grant(local, member)?,
            Self::Unit { units, unit, slot } => Some(
                held.access(&units.state)
                    .expect("Unit")
                    .unit_observation(unit, slot, member)?
                    .grant,
            ),
            Self::Pend(observation) => {
                observation.check(held)?;
                Some(observation.grant())
            }
            Self::Nest { grant, .. } => Some(grant),
            Self::Flat(_) | Self::Cell(_) => None,
        };
        if exact != grant {
            return super::super::service::trace_gone("TRACE D: discovered grant differs Gone\n", Err(Error::Gone));
        }
        if let Some(grant) = grant {
            let expected = match *self {
                Self::Tick { local, .. } | Self::Copy { local, .. } => local.target(),
                _ => tock_use,
            };
            if grant.target() != expected {
                return super::super::service::trace_gone("TRACE D: use target differs Gone\n", Err(Error::Gone));
            }
            if !grant.registered(held)? {
                return super::super::service::trace_gone("TRACE D: Pend use absent Gone\n", Err(Error::Gone));
            }
        }
        Ok(())
    }
}

impl Route<ShutObservation, RegisteredUse> {
    pub(in crate::cross::execution::wait) fn retire(
        self,
        held: &mut TurnAccess<'_>,
        member: Member,
        grant: Option<Registration>,
    ) {
        if let Self::Pend(observation) = self {
            observation.retire(held);
            return;
        }
        if let Some(grant) = grant {
            grant.unregister(held).expect("original linked branch");
        }
        match self {
            Self::Tick { tick, local } => tick.local(held).retire(local, member),
            Self::Copy {
                queue,
                id,
                waits,
                local,
                ..
            } => {
                waits.local(held).retire(local, member);
                queue.release(held, id, waits.owner());
            }
            Self::Unit { units, unit, slot } => {
                held.access(&units.state).expect("Unit").remove_observation(
                    unit,
                    slot,
                    ObservationLocator {
                        member,
                        grant: grant.expect("original INSPECT use"),
                    },
                )
            }
            Self::Nest { source, .. } => source.release(held),
            Self::Flat(receipt) => receipt.release(held),
            Self::Cell(_) => {}
            Self::Pend(_) => unreachable!("settled Pend observation"),
        }
    }
}
