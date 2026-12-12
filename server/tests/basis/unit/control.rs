//! Checked Unit service admission, including real Cage delivery and machine leave.

use super::{dispatch, execution};
use core::sync::atomic::{AtomicBool, Ordering};
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::inspection::{Inspection, ObservedEnd};
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::occupancy::stop as execution_stop;
use limen_server::cross::occupancy::stop::Error as StopError;
use limen_server::cross::occupancy::stop::Stop;
use limen_server::{
    basis::{
        cage::CageStorage,
        pend::{self, HoldingAccess, HoldingSlot, RootSupply},
        sign::Tick,
        unit::{End, Error as UnitError, UnitPermit, UnitRights},
    },
    cross::{
        holding::{CageSource, SourceError},
        park::{self as handoff, WaitSet, WaitSource},
    },
    utils::sync::treaty::{TurnLock, TurnMode::Slow},
};

static SET: WaitSet<1, 1> = WaitSet::new();
static ROOT: HoldingSlot<UnitPermit> = HoldingSlot::new();
static VIEW: HoldingSlot<UnitPermit> = HoldingSlot::new();
static CAGE: CageStorage = CageStorage::new();
static STOP: TurnLock<Option<HoldingAccess<UnitPermit>>> = TurnLock::new(None);
static TICK: Tick<1> = Tick::new();

fn stopped(current: &mut Current) -> u64 {
    let execution = execution();
    let source = STOP.acquire(Option::take).unwrap().unwrap();
    assert_eq!(
        execution_stop::stop_with_permit(&execution.units, &execution.room, source, Slow),
        Ok(Stop::Selected)
    );
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, current.id()),
        Err(EndingError::Busy)
    );
    current.yield_now().expect("actual terminal leave");
    panic!("cancelled stack resumed");
}

fn parked(current: &mut Current) -> u64 {
    unsafe { current.wait_any(&SET, &[WaitSource::Tick(&TICK)]) }.unwrap();
    panic!("terminated parked continuation resumed")
}

static CLEANED: AtomicBool = AtomicBool::new(false);

fn owes_cleanup(current: &mut Current) -> u64 {
    struct Obligation;
    impl Drop for Obligation {
        fn drop(&mut self) {
            assert!(!CLEANED.swap(true, Ordering::AcqRel));
        }
    }
    let _obligation = Obligation;
    yielded(current)
}

fn yielded(current: &mut Current) -> u64 {
    current.yield_now().unwrap();
    73
}

pub(super) fn check() {
    let execution = execution();
    let (units, room) = (&execution.units, &execution.room);
    let unit = unsafe { limen_server::cross::founding::create_stoppable(units, stopped) }.unwrap();
    static RUNNING_HOME: UnitHome = UnitHome::new();
    let (_home, unit_object) = RUNNING_HOME.publish(units, unit);
    let (root, role) = unit_object
        .issue_permit(
            units,
            UnitRights::ALL,
            RootSupply::new(super::unit_material::supply(), &ROOT),
            Slow,
        )
        .unwrap();
    let (view, view_role) = units
        .derive_permit(
            root,
            super::unit_material::supply(),
            &VIEW,
            UnitRights::INSPECT,
            Slow,
        )
        .unwrap();
    assert_eq!(
        admission::submit_with_permit(units, room, view, Slow),
        Err(AdmissionError::Denied)
    );
    assert_eq!(
        execution_stop::stop_with_permit(units, room, view, Slow),
        Err(StopError::Denied)
    );
    let mut page = [None; 1];
    assert_eq!(
        limen_server::cross::inspection::inspect_members_with_permit(
            units, view, unit, None, &mut page, Slow
        ),
        Err(limen_server::cross::inspection::Error::Denied)
    );
    let members = limen_server::cross::inspection::inspect_members_with_permit(
        units, root, unit, None, &mut page, Slow,
    )
    .unwrap();
    assert_eq!((members.count, members.has_more), (0, false));

    let cage = CAGE.create().unwrap();
    let incoming = cage.reserve().unwrap();
    let handle = limen_server::cross::holding::unit::transfer_permit_to_cage(
        units, view, &cage, incoming, Slow,
    )
    .unwrap();
    let observer = (CageSource::from_owner(&cage), handle);
    assert!(limen_server::cross::inspection::inspect_with_permit(units, view, Slow).is_err());
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(units, observer, Slow),
        Ok(Inspection::Live)
    );
    let incoming = cage.reserve().unwrap();
    let controller = limen_server::cross::holding::unit::share_permit_to_cage(
        units, root, &cage, incoming, Slow,
    )
    .unwrap();
    let submitter = (CageSource::from_owner(&cage), controller);
    admission::submit_with_permit(units, room, submitter, Slow).unwrap();
    STOP.acquire(|slot| *slot = Some(root)).unwrap();
    let occupancy = dispatch(unit);
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(units, observer, Slow),
        Ok(Inspection::Ending)
    );
    assert_eq!(
        execution_stop::stop_with_permit(units, room, submitter, Slow),
        Ok(Stop::Ending)
    );
    assert_eq!(
        ending::finish_end(units, room, unit),
        Err(EndingError::Busy)
    );
    occupancy_leave::vacate(units, room, &execution.dispatchers, occupancy).unwrap();
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(units, observer, Slow),
        Ok(Inspection::Ended(ObservedEnd::Stopped))
    );
    assert_eq!(
        execution_stop::stop_with_permit(units, room, submitter, Slow),
        Ok(Stop::Ended)
    );
    assert_eq!(unit_object.reap(units, Slow), Err(UnitError::Inspected));
    role.revoke().unwrap();
    assert_eq!(
        limen_server::cross::inspection::inspect_with_permit(units, observer, Slow),
        Err(limen_server::cross::inspection::Error::Source(
            SourceError::Pend(pend::Error::Revoked)
        ))
    );
    assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
    submitter.0.release(submitter.1, Slow).unwrap();
    observer.0.release(observer.1, Slow).unwrap();
    assert!(limen_server::cross::inspection::inspect_with_permit(units, observer, Slow).is_err());
    root.release().unwrap();
    super::unit_derived::discover(super::unit_material::supply(), view_role.pend_id())
        .reclaim(Slow)
        .unwrap();
    super::unit_roots::discover(&unit_object, super::unit_material::supply(), role.pend_id())
        .reclaim(Slow)
        .unwrap();

    // Stop may select an already parked stack only with the original wait
    // owner. Its dispatcher receipt is still required to release the Room.
    let unit = unsafe { limen_server::cross::founding::create_stoppable(units, parked) }.unwrap();
    static PARKED_HOME: UnitHome = UnitHome::new();
    let (_home, unit_object) = PARKED_HOME.publish(units, unit);
    let (root, role) = unit_object
        .issue_permit(
            units,
            UnitRights::ALL,
            RootSupply::new(super::unit_material::supply(), &ROOT),
            Slow,
        )
        .unwrap();
    admission::submit_with_permit(units, room, root, Slow).unwrap();
    let occupancy = dispatch(unit);
    assert_eq!(
        execution_stop::stop_with_permit(units, room, root, Slow),
        Err(StopError::Busy)
    );
    assert_eq!(
        handoff::stop_wait_with_permit(units, room, &SET, occupancy.admission(), root, Slow),
        Ok(Stop::Selected)
    );
    assert_eq!(
        ending::finish_end(units, room, unit),
        Err(EndingError::Busy)
    );
    occupancy_leave::vacate(units, room, &execution.dispatchers, occupancy).unwrap();
    handoff::service_waits(
        units,
        room,
        &execution.dispatchers,
        &SET,
        core::num::NonZeroUsize::MIN,
    )
    .unwrap();
    ending::finish_end(units, room, unit).unwrap();
    root.release().unwrap();
    assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
    super::unit_roots::discover(&unit_object, super::unit_material::supply(), role.pend_id())
        .reclaim(Slow)
        .unwrap();
    check_withdrawn();
}

// A regular Kernel entry can be cancelled before it starts. Once it yields,
// only its certified counterpart can abandon that continuation after withdrawal.
fn check_withdrawn() {
    let execution = execution();
    let (units, room) = (&execution.units, &execution.room);
    for stoppable in [false, true] {
        let unit = if stoppable {
            unsafe { limen_server::cross::founding::create_stoppable(units, yielded) }
        } else {
            unsafe { limen_server::cross::founding::create(units, owes_cleanup) }
        }
        .unwrap();
        static UNIT_HOME: [UnitHome; 2] = [const { UnitHome::new() }; 2];
        let (_home, unit_object) = UNIT_HOME[usize::from(stoppable)].publish(units, unit);
        let (controller, role) = unit_object
            .issue_permit(
                units,
                UnitRights::ALL,
                RootSupply::new(super::unit_material::supply(), &ROOT),
                Slow,
            )
            .unwrap();
        let admission = admission::submit_with_permit(units, room, controller, Slow).unwrap();
        let occupancy = dispatch(unit);
        occupancy_leave::vacate(units, room, &execution.dispatchers, occupancy).unwrap();
        admission::withdraw_ready(units, room, unit, admission).unwrap();
        assert_eq!(
            ending::stop_dormant(units, room, unit),
            Err(EndingError::Busy)
        );
        let end = if stoppable {
            assert_eq!(
                execution_stop::stop_with_permit(units, room, controller, Slow),
                Ok(Stop::Selected)
            );
            ending::finish_end(units, room, unit).unwrap();
            End::Cancelled
        } else {
            assert!(!CLEANED.load(Ordering::Acquire));
            assert_eq!(
                execution_stop::stop_with_permit(units, room, controller, Slow),
                Err(StopError::Busy)
            );
            admission::submit_with_permit(units, room, controller, Slow).unwrap();
            super::finish(unit, dispatch(unit), 73);
            assert!(CLEANED.load(Ordering::Acquire));
            assert_eq!(
                limen_server::cross::inspection::inspect_with_permit(units, controller, Slow),
                Ok(Inspection::Ended(ObservedEnd::Returned { value: 73 }))
            );
            End::Returned { value: 73 }
        };
        controller.release().unwrap();
        assert_eq!(unit_object.reap(units, Slow), Ok(end));
        super::unit_roots::discover(&unit_object, super::unit_material::supply(), role.pend_id())
            .reclaim(Slow)
            .unwrap();
    }
}
