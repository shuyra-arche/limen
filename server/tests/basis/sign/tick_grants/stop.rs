//! A Park keeps its accepted LISTEN use through withdrawal, STOP and native Vacate.
use super::limen_server::basis::{
    cage::{CageStorage, ObjectSlot},
    sign::{TickOwner, TickPublication},
};
use super::{dispatch, service, vacate};
use core::mem::MaybeUninit;
use guest::execution::Resident;
use guest::execution::UnitHome;
use limen_server::cross::admission;
use limen_server::cross::admission::Error as AdmissionError;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::stop::Stop;
use limen_server::{
    basis::{
        pend::{self, BranchRevoker, HoldingAccess, HoldingSlot, RootSupply},
        sign::{SignPermit, SignRights, Tick, TickGrants, WaitOutcome},
        unit::{End, UnitPermit, UnitRights},
    },
    cross::{
        execution::Error,
        park::{self as execution, WaitSet, WaitSource},
    },
    metal::sync::treaty::{TurnLock, TurnMode::Slow},
};

static HOME: CageStorage = CageStorage::new();
static SLOT: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
static SET: WaitSet<1, 1> = WaitSet::new();
static mut GRANTS: TickGrants<2> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<1>> = MaybeUninit::uninit();
static ROOT: HoldingSlot<SignPermit> = HoldingSlot::new();

fn tick() -> &'static Tick<1> {
    unsafe { (&*(&raw const TICK)).assume_init_ref() }
}
static WRONG: WaitSet<1, 1> = WaitSet::new();
static LISTEN: HoldingSlot<SignPermit> = HoldingSlot::new();
static STOP: HoldingSlot<UnitPermit> = HoldingSlot::new();
static SOURCE: TurnLock<Option<HoldingAccess<SignPermit>>> = TurnLock::new(None);

fn listen(current: &mut Current) -> u64 {
    let source = SOURCE.acquire(Option::take).unwrap().unwrap();
    match unsafe {
        current.wait_any(
            &SET,
            &[WaitSource::Listen {
                tick: tick(),
                permit: source.into(),
            }],
        )
    }
    .unwrap()
    .outcome
    {
        WaitOutcome::Cancelled => 1,
        WaitOutcome::Event => 2,
        other => panic!("unexpected resumed Tick outcome {other:?}"),
    }
}

fn retained(role: &BranchRevoker) {
    assert_eq!(
        super::derived::discover(super::wait_material::sign::supply(), role.pend_id())
            .reclaim(Slow),
        Err(pend::Error::References)
    );
}

fn run(
    runtime: &'static Resident,
    producer: HoldingAccess<SignPermit>,
    source: HoldingAccess<SignPermit>,
    role: BranchRevoker,
    stop: bool,
    already_left: bool,
) {
    let records = super::wait_material::unit::supply();
    let (units, room) = (&runtime.units, &runtime.room);
    let unit = unsafe { limen_server::cross::founding::create_stoppable(units, listen) }.unwrap();
    static UNIT_HOME: [UnitHome; 4] = [const { UnitHome::new() }; 4];
    let (_home, unit_object) =
        UNIT_HOME[2 * usize::from(stop) + usize::from(already_left)].publish(units, unit);
    let (controller, control_role) = unit_object
        .issue_permit(
            units,
            UnitRights::STOP,
            RootSupply::new(records, &STOP),
            Slow,
        )
        .unwrap();
    SOURCE.acquire(|slot| *slot = Some(source)).unwrap();
    let admission = admission::submit(units, room, unit).unwrap();
    let original = dispatch(runtime, unit);
    assert_eq!(original.admission(), admission);
    // Losing the installing holding does not cancel the already accepted use.
    source.release().unwrap();
    retained(&role);
    if already_left {
        vacate(runtime, original);
    } else {
        tick().raise_with_permit(producer, Slow).unwrap();
        assert_eq!(service(runtime, &SET), 0);
        assert!(tick().lower_with_permit(producer, Slow).unwrap());
        // Revocation after the selected Event cannot overwrite it or release
        // the observation before its actual departure.
        role.revoke().unwrap();
        retained(&role);
    }
    if stop {
        assert_eq!(
            execution::stop_wait_with_permit(units, room, &WRONG, admission, controller, Slow),
            Err(Error::Gone)
        );
        assert_eq!(
            execution::stop_wait_with_permit(units, room, &SET, admission, controller, Slow),
            Ok(Stop::Selected)
        );
        assert_eq!(
            execution::stop_wait_with_permit(units, room, &SET, admission, controller, Slow),
            Ok(Stop::Ending)
        );
        assert_eq!(
            ending::finish_end(units, room, unit),
            Err(EndingError::Busy)
        );
    } else {
        assert_eq!(
            execution::withdraw_wait(units, room, &WRONG, unit, admission),
            Err(Error::Gone)
        );
        execution::withdraw_wait(units, room, &SET, unit, admission).unwrap();
        execution::withdraw_wait(units, room, &SET, unit, admission).unwrap();
        assert_eq!(
            admission::submit(units, room, unit),
            Err(AdmissionError::Busy)
        );
    }
    if !already_left {
        assert_eq!(service(runtime, &SET), 0);
        retained(&role);
        vacate(runtime, original);
    }
    retained(&role);
    assert_eq!(service(runtime, &SET), 1);
    assert_eq!(service(runtime, &SET), 0);
    super::derived::discover(super::wait_material::sign::supply(), role.pend_id())
        .reclaim(Slow)
        .unwrap();
    if stop {
        ending::finish_end(units, room, unit).unwrap();
        assert_eq!(unit_object.reap(units, Slow), Ok(End::Cancelled));
    } else {
        assert_eq!(
            ending::stop_dormant(units, room, unit),
            Err(EndingError::Busy)
        );
        let next = admission::submit(units, room, unit).unwrap();
        assert_ne!(next, admission);
        let expected = if already_left { 1 } else { 2 };
        let occupancy = dispatch(runtime, unit);
        vacate(runtime, occupancy);
        ending::finish_end(units, room, unit).unwrap();
        assert_eq!(
            unit_object.reap(units, Slow),
            Ok(End::Returned { value: expected })
        );
    }
    controller.release().unwrap();
    super::wait_material::unit_roots::discover(&unit_object, records, control_role.pend_id())
        .reclaim(Slow)
        .unwrap();
}

pub(super) fn check(runtime: &'static Resident) {
    let records = super::wait_material::sign::supply();
    // Install the original two-position grant inventory before dispatching a listener.
    let supply = unsafe { Tick::with_grants(&mut *(&raw mut TICK), &mut *(&raw mut GRANTS)) };
    let home = HOME.create().unwrap();
    let TickPublication {
        object,
        id,
        holding: producer,
        revoker: original,
    } = supply
        .create_tick(
            home.directory(),
            &SLOT,
            SignRights::ALL,
            RootSupply::new(records, &ROOT),
            Slow,
        )
        .unwrap();
    for stop in [false, true] {
        for already_left in [false, true] {
            let (listen, role) = tick()
                .derive_permit(producer, records, &LISTEN, SignRights::LISTEN, Slow)
                .unwrap();
            run(runtime, producer, listen, role, stop, already_left);
            tick().collect_grants(id, 2).unwrap();
        }
    }
    producer.release().unwrap();
    tick().collect_grants(id, 2).unwrap();
    let returned = super::publication::detach(&object, &SLOT);
    returned.take().unwrap().retire().unwrap();
    super::publication::root(&object, records, original.pend_id())
        .reclaim(Slow)
        .unwrap();
    returned.retire(Slow).unwrap();
}
