//! Stop on either side of the dispatcher settling the same native suspension.

use super::enter;
use core::{
    ops::Range,
    sync::atomic::{AtomicU8, Ordering},
};
use guest::execution::Resident;
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::occupancy::stop as execution_stop;
use limen_server::cross::occupancy::stop::Error as StopError;
use limen_server::cross::occupancy::stop::Stop;
use limen_server::{
    basis::{
        pend::{HoldingSlot, RootSupply},
        room::Occupancy,
        unit::{End, Lifecycle, UnitPermit, UnitRights},
    },
    metal::sync::treaty::TurnMode::Slow,
};

static CONTROL: HoldingSlot<UnitPermit> = HoldingSlot::new();
static WAIT: AtomicU8 = AtomicU8::new(1);

fn work(current: &mut Current) -> u64 {
    // The loop owns no borrowed storage, destructor or external effect.
    super::super::preemption_wait(&WAIT);
    current.yield_now().unwrap();
    9
}

pub(super) fn check(
    execution: &'static Resident,
    span: Range<usize>,
    dispatch_with_timer: &mut impl FnMut(&dyn Fn() -> Occupancy) -> Occupancy,
) {
    let records = super::super::super::wait_material::unit::supply();
    let (units, room, dispatchers) = (&execution.units, &execution.room, &execution.dispatchers);
    for settle_first in [false, true] {
        let unit =
            unsafe { limen_server::cross::founding::create_preemptible(units, work, span.clone()) }
                .unwrap();
        static INTERRUPTED_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
        let (_home, unit_object) = INTERRUPTED_HOME[usize::from(settle_first)].publish(units, unit);
        let (control, role) = unit_object
            .issue_permit(
                units,
                UnitRights::STOP,
                RootSupply::new(records, &CONTROL),
                Slow,
            )
            .unwrap();
        admission::submit(units, room, unit).unwrap();
        let original = dispatch_with_timer(&|| enter(execution));
        assert_eq!(original.unit(), unit);
        occupancy_leave::vacate(units, room, dispatchers, original).unwrap();
        let second = dispatch_with_timer(&|| enter(execution));
        assert_ne!(second, original);
        if settle_first {
            occupancy_leave::vacate(units, room, dispatchers, second).unwrap();
        }
        assert_eq!(
            execution_stop::stop_with_permit(units, room, control, Slow),
            Err(StopError::Busy)
        );
        assert_eq!(
            unsafe {
                execution_stop::stop_preempted_with_permit(
                    units,
                    room,
                    dispatchers,
                    original,
                    control,
                    Slow,
                )
            },
            Err(if settle_first {
                StopError::Gone
            } else {
                StopError::Busy
            })
        );
        assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
        assert_eq!(
            dispatchers.pending_leave(),
            Ok((!settle_first).then_some(second))
        );
        assert_eq!(
            unsafe {
                execution_stop::stop_preempted_with_permit(
                    units,
                    room,
                    dispatchers,
                    second,
                    control,
                    Slow,
                )
            },
            Ok(Stop::Selected)
        );
        assert_eq!(dispatchers.pending_leave(), Ok(None));
        assert_eq!(
            execution_stop::stop_with_permit(units, room, control, Slow),
            Ok(Stop::Ending)
        );
        ending::finish_end(units, room, unit).unwrap();
        control.release().unwrap();
        assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
        super::super::super::wait_material::unit_roots::discover(
            &unit_object,
            records,
            role.pend_id(),
        )
        .reclaim(Slow)
        .unwrap();
    }

    // The same registered entry may also yield outside the appointed span.
    // Passing its real Leave is insufficient to discard a cooperative stack.
    let unit =
        unsafe { limen_server::cross::founding::create_preemptible(units, work, span) }.unwrap();
    static YIELDED_HOME: UnitHome = UnitHome::new();
    let (_home, unit_object) = YIELDED_HOME.publish(units, unit);
    let (control, role) = unit_object
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(records, &CONTROL),
            Slow,
        )
        .unwrap();
    WAIT.store(0, Ordering::Release);
    admission::submit(units, room, unit).unwrap();
    let yielded = enter(execution);
    let stop = || unsafe {
        execution_stop::stop_preempted_with_permit(units, room, dispatchers, yielded, control, Slow)
    };
    assert_eq!(stop(), Err(StopError::Busy));
    occupancy_leave::vacate(units, room, dispatchers, yielded).unwrap();
    assert_eq!(stop(), Err(StopError::Busy));
    let returned = enter(execution);
    occupancy_leave::vacate(units, room, dispatchers, returned).unwrap();
    ending::finish_end(units, room, unit).unwrap();
    control.release().unwrap();
    assert_eq!(
        unit_object.reap(units, Slow),
        Ok(End::Returned { value: 9 })
    );
    super::super::super::wait_material::unit_roots::discover(&unit_object, records, role.pend_id())
        .reclaim(Slow)
        .unwrap();
}
