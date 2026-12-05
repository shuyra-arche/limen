//! Externally held inspection grants retain only the original End.

use super::execution;
use guest::execution::UnitHome;
use limen_server::{
    basis::{
        pend::{self, DirectSlot},
        unit::{End, Error, Lifecycle, PermitError, UnitId, UnitPermit, UnitRights},
    },
    cross::execution as handoff,
    metal::sync::treaty::TurnMode::Slow,
};

static ROOT: DirectSlot<UnitPermit> = DirectSlot::new();
static CHILD: DirectSlot<UnitPermit> = DirectSlot::new();
static SHARED: DirectSlot<UnitPermit> = DirectSlot::new();
static MOVED: DirectSlot<UnitPermit> = DirectSlot::new();
static CONTROL: DirectSlot<UnitPermit> = DirectSlot::new();

fn dormant() -> UnitId {
    unsafe { handoff::create(&execution().units, |_| panic!("dormant Unit dispatched")) }.unwrap()
}

fn end(unit: UnitId) {
    let execution = execution();
    handoff::stop_dormant(&execution.units, &execution.room, unit).unwrap();
    handoff::finish_end(&execution.units, &execution.room, unit).unwrap();
}

pub(super) fn check() {
    let units = &execution().units;
    let unit = dormant();
    super::trace_stack("direct inspection target created");
    static INSPECTION_HOME: UnitHome = UnitHome::new();
    let (_home, unit_object) = INSPECTION_HOME.publish(units, unit);
    let (root, original) = unit_object
        .issue_permit(units, UnitRights::INSPECT, &ROOT, Slow)
        .unwrap();
    super::trace_stack("direct inspection root issued");
    assert!(matches!(
        units.derive_permit(root, &CHILD, UnitRights::STOP, Slow),
        Err(PermitError::Rights)
    ));
    let (child, derived) = units
        .derive_permit(root, &CHILD, UnitRights::INSPECT, Slow)
        .unwrap();
    let shared = units.share_permit(root, &SHARED, Slow).unwrap();
    let moved = units.transfer_permit(root, &MOVED, Slow).unwrap();
    assert_eq!(shared.pend_id(), moved.pend_id());
    assert!(root.release().is_err());
    end(unit);
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Ended(End::Cancelled)));
    assert_eq!(unit_object.reap(units, Slow), Err(Error::Inspected));
    shared.release().unwrap();
    assert_eq!(unit_object.reap(units, Slow), Err(Error::Inspected));
    moved.release().unwrap();
    // Exhausting the ancestor's last holder leaves the child's independently
    // installed INSPECT valid. Closing the ancestor blocks it immediately.
    assert_eq!(unit_object.reap(units, Slow), Err(Error::Inspected));
    original.revoke().unwrap();
    assert!(matches!(
        units.share_permit(child, &SHARED, Slow),
        Err(PermitError::Pend(pend::Error::Revoked))
    ));
    assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
    child.release().unwrap();
    CHILD.reclaim(derived.pend_id(), Slow).unwrap();
    ROOT.reclaim(original.pend_id(), Slow).unwrap();
    super::trace_stack("direct inspection branch reclaimed");

    // Control grants can still exist when their target is reaped and reused.
    let next = dormant();
    assert_ne!(unit, next);
    static CONTROL_HOME: UnitHome = UnitHome::new();
    let (_home, next_object) = CONTROL_HOME.publish(units, next);
    let (control, control_root) = next_object
        .issue_permit(
            units,
            UnitRights::SUBMIT
                .union(UnitRights::STOP)
                .union(UnitRights::MEMBERS)
                .union(UnitRights::ADMIT_MEMBER),
            &CONTROL,
            Slow,
        )
        .unwrap();
    end(next);
    assert_eq!(next_object.reap(units, Slow), Ok(End::Cancelled));
    let replacement = dormant();
    assert_ne!(replacement, next);
    assert!(matches!(
        units.derive_permit(control, &CHILD, UnitRights::STOP, Slow),
        Err(PermitError::Unit(Error::Gone))
    ));
    control.release().unwrap();
    CONTROL.reclaim(control_root.pend_id(), Slow).unwrap();
    end(replacement);
    assert_eq!(units.reap(replacement), Ok(End::Cancelled));
}
