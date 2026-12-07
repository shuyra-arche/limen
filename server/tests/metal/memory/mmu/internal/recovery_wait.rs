//! Wait on a different Context's projection and original recovery decision.

use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        nest::{ContextId, ContextPermit, Nest, ProjectionId, RecoveryAttempt},
        pend::HoldingAccess,
        room::Occupancy,
        sign::{WaitOutcome, WaitResult},
        unit::{End, Lifecycle},
    },
    cross::{
        custody::internal::ContextSlot,
        park::{self as execution, WaitProgress, WaitSet, WaitSource},
    },
    metal::sync::treaty::TurnLock,
};

type Grant = HoldingAccess<ContextPermit>;
static SET: WaitSet<1, 1> = WaitSet::new();
static PARKED: TurnLock<Option<Occupancy>> = TurnLock::new(None);
static INPUT: TurnLock<Option<Arm>> = TurnLock::new(None);

#[derive(Clone, Copy)]
pub(crate) enum Subject {
    Projection(ProjectionId, u64),
    Recovery(RecoveryAttempt),
}

#[derive(Clone, Copy)]
pub(crate) struct Arm {
    pub(crate) nest: &'static Nest,
    pub(crate) execution: (ContextId, Grant),
    pub(crate) permit: Grant,
    pub(crate) subject: Subject,
    pub(crate) expected: WaitOutcome,
}

pub(crate) enum Step {
    Arm(Arm),
    Quiet,
    Select,
    Finish,
}

fn wait(current: &mut Current) -> u64 {
    let input = INPUT.acquire(|input| input.take().unwrap()).unwrap();
    let permit = input.permit.into();
    let source = match input.subject {
        Subject::Projection(projection, revision) => WaitSource::NestAccessible {
            nest: input.nest,
            projection,
            revision,
            permit,
        },
        Subject::Recovery(attempt) => WaitSource::NestRecovery {
            nest: input.nest,
            attempt,
            permit,
        },
    };
    assert_eq!(
        unsafe { current.wait_any(&SET, &[source]) },
        Ok(WaitResult {
            outcome: input.expected,
            source: Some(0)
        })
    );
    81
}

fn service(runtime: &Resident) -> WaitProgress {
    execution::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        &SET,
        NonZeroUsize::MIN,
    )
    .unwrap()
}

fn vacate(runtime: &Resident, original: Occupancy) {
    occupancy_leave::vacate(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        original,
    )
    .unwrap();
}

pub(crate) fn on_peer(runtime: &'static Resident, slot: &ContextSlot, step: Step) {
    let enter = || {
        occupancy_entry::enter(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            runtime.terminal,
        )
        .unwrap()
        .unwrap()
    };
    match step {
        Step::Arm(input) => {
            INPUT
                .acquire(|slot| assert!(slot.replace(input).is_none()))
                .unwrap();
            let (context, permit) = input.execution;
            let unit = unsafe {
                limen_server::cross::founding::create_with_context_permit(
                    &runtime.units,
                    wait,
                    slot.execution_binding(context).unwrap(),
                    permit,
                    None,
                )
            }
            .unwrap();
            admission::submit(&runtime.units, &runtime.room, unit).unwrap();
            let original = enter();
            assert_eq!(original.unit(), unit);
            assert_eq!(runtime.units.lifecycle(unit), Ok(Lifecycle::Living));
            PARKED
                .acquire(|slot| assert!(slot.replace(original).is_none()))
                .unwrap();
        }
        Step::Quiet => assert_eq!(
            service(runtime),
            WaitProgress {
                settled: 0,
                recheck: false
            }
        ),
        Step::Select => assert_eq!(
            service(runtime),
            WaitProgress {
                settled: 0,
                recheck: true
            }
        ),
        Step::Finish => {
            let original = PARKED.acquire(|slot| slot.take().unwrap()).unwrap();
            let unit = original.unit();
            vacate(runtime, original);
            assert_eq!(
                service(runtime),
                WaitProgress {
                    settled: 1,
                    recheck: false
                }
            );
            let returned = enter();
            assert_eq!(returned.unit(), unit);
            vacate(runtime, returned);
            ending::finish_end(&runtime.units, &runtime.room, unit).unwrap();
            assert_eq!(runtime.units.reap(unit), Ok(End::Returned { value: 81 }));
        }
    }
}
