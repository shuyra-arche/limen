//! Select one Unit End from the original stopped fault or its accepted wait.
use super::{DispatchSet, Error, FaultStep, Occupancy, Room, Stopped};
use crate::cross::continuation::{ExecutionEntry, UnitPool, check_dispatchers, with_unit_room};
use crate::{
    basis::{
        nest::{self, DeckLocator, RecoveryAddress, SpanId, SpanPhase},
        room::LeaveDestination,
        sign::{Sign, SignId},
        unit::{End, ExecutionCause, ExecutionFault, FaultReason, Lifecycle},
    },
    metal::{
        chrono::treaty::Clock,
        processor::treaty::PageFaultOrigin,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

pub(super) fn source_shut(
    held: &mut TurnAccess<'_>,
    binding: DeckLocator,
    span: SpanId,
) -> Result<bool, Error> {
    if span.0.scope() != binding.id() {
        return Ok(false);
    }
    match held
        .access(binding.state())
        .expect("original Nest")
        .span_observation(span)
    {
        Ok(original) => Ok(original.phase == SpanPhase::Shutting),
        Err(nest::Error::Gone) => Ok(true),
        Err(error) => Err(error.into()),
    }
}

/// End the exact stopped fault. A Unit without a recovery binding has no path
/// to resume the instruction. A bound, live source may still recover, so an
/// explicit decision to stop that Unit is reported as cancellation.
pub fn end_page_fault(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
) -> Result<(), Error> {
    end_stopped(units, room, dispatchers, occupancy, None)
}

struct Rejected<'a> {
    stopped: &'a Stopped<'a>,
    sign: SignId,
    clock: &'a Clock,
    error: Error,
}

pub(super) fn end_rejected<const N: usize>(
    stopped: &Stopped<'_>,
    sign: &Sign<'_, N, Occupancy>,
    error: Error,
) -> Result<(), Error> {
    end_stopped(
        stopped.units,
        stopped.room,
        stopped.dispatchers,
        stopped.occupancy,
        Some(Rejected {
            stopped,
            sign: sign.identity(),
            clock: sign.clock,
            error,
        }),
    )
}

fn end_stopped(
    units: &UnitPool,
    room: &Room,
    dispatchers: &DispatchSet<Occupancy>,
    occupancy: Occupancy,
    rejected: Option<Rejected<'_>>,
) -> Result<(), Error> {
    check_dispatchers(room, dispatchers)?;
    room.check_scope(occupancy.unit().scope())?;
    let (_, local) = dispatchers.resident_dispatcher()?;
    let receipt = local
        .stopped()
        .filter(|r| r.occupancy() == occupancy)
        .ok_or(Error::Gone)?;
    let report = receipt.page_fault().ok_or(Error::State)?;
    if report.origin == PageFaultOrigin::User {
        if rejected.is_some() {
            return Err(Error::Unsupported);
        }
        return with_unit_room(units, room, |units, room| {
            let phase = units.lifecycle(occupancy.unit())?;
            let binding = units.binding(occupancy.unit())?.ok_or(Error::Gone)?;
            if !matches!(binding.entry, ExecutionEntry::User8004(_)) || binding.fault().is_some() {
                return Err(Error::Unsupported);
            }
            room.check_unfunded(occupancy)?;
            room.request_leave(occupancy, LeaveDestination::Release)?;
            if phase == Lifecycle::Living {
                units
                    .begin_end(
                        occupancy.unit(),
                        End::Faulted(ExecutionFault {
                            instruction: Some(report.pc),
                            cause: ExecutionCause::Page,
                            reason: FaultReason::NoRecoveryPath,
                        }),
                    )
                    .expect("original live User Unit");
            }
            // If a concurrent Stop already selected End, this only settles
            // its original machine departure. The decision is not replaced.
            room.vacate(receipt).expect("original User departure");
            local.settle(receipt);
            Ok(())
        });
    }
    let origin = units.state.acquire(|u| {
        let (binding, _) = u.live(occupancy.unit())?;
        Ok::<_, Error>(
            binding.fault().zip(
                binding
                    .memory
                    .reference()
                    .map(|reference| reference.binding()),
            ),
        )
    })??;
    let mut space = TurnWorkspace::<4>::new();
    let mut plan = space.plan();
    plan.insert(&room.state).expect("Room");
    plan.insert(&units.state).expect("Unit");
    if let Some((slot, binding)) = origin {
        slot.plan(&mut plan).expect("original fault");
        plan.insert(binding.state()).expect("original Nest");
    }
    plan.acquire(TurnMode::Slow, |held| {
        let binding = held
            .access(&units.state)
            .expect("Unit")
            .live(occupancy.unit())?
            .0;
        if binding.fault().map(core::ptr::from_ref)
            != origin.map(|(slot, _)| core::ptr::from_ref(slot))
        {
            return Err(Error::Gone);
        }
        let (end, notice) = match origin {
            None if rejected.is_some() => return Err(Error::Gone),
            None => (
                End::Faulted(ExecutionFault::kernel_page(FaultReason::NoRecoveryPath)),
                None,
            ),
            Some((slot, binding)) => {
                let state = slot.observe(held, occupancy.unit())?;
                if let Some(last) = &rejected {
                    if !core::ptr::eq(last.stopped.slot, slot) || last.stopped.report != report {
                        return Err(Error::Gone);
                    }
                    if last.sign != state.sign {
                        return Err(Error::Timing);
                    }
                    // A concurrent publication accepted the original attempt.
                    // A failed private preparation cannot cancel that effect.
                    if !matches!(state.step, FaultStep::Bound) {
                        return Err(Error::Busy);
                    }
                }
                let end = if source_shut(held, binding, state.span)? {
                    End::Faulted(ExecutionFault::kernel_page(FaultReason::SourceShut))
                } else if let Some(last) = rejected {
                    // Delivery may have failed before the final Turn. A
                    // concurrent projection or replacement cannot be omitted
                    // when selecting a permanent reason for this access.
                    let terms = RecoveryAddress {
                        context: binding.context(),
                        span: state.span,
                        address: report.address.into(),
                        access: super::qualification::access(report.cause),
                    };
                    let nest = held.access(binding.state()).expect("original Nest");
                    let (_, extent) = nest.checked_recovery_extent(terms)?;
                    nest.check_fault_position(terms, extent.range)?;
                    let reason =
                        if last.clock.sample().ok_or(Error::Timing)?.count() >= state.deadline {
                            FaultReason::TimedOut
                        } else if last.error == Error::Timing {
                            return Err(Error::Timing);
                        } else {
                            FaultReason::DeliveryUnavailable
                        };
                    End::Faulted(ExecutionFault::kernel_page(reason))
                } else {
                    End::Cancelled
                };
                (end, state.step.notice())
            }
        };
        let (units, room) = held
            .access_pair(&units.state, &room.state)
            .expect("Room and Unit");
        room.check_unfunded(occupancy)?;
        room.request_leave(occupancy, LeaveDestination::Release)?;
        units
            .begin_end(occupancy.unit(), end)
            .expect("original stopped Unit");
        room.vacate(receipt).expect("original fault departure");
        if let (Some((_, binding)), Some(notice)) = (origin, notice) {
            binding
                .owner()
                .close_fault_attempt(notice.attempt.request, held);
        }
        local.settle(receipt);
        Ok(())
    })?
}
