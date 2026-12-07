//! Release phases and original receipts on the actual resident dispatcher.

use core::{mem::MaybeUninit, num::NonZeroUsize};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        cage::{
            self, CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published,
        },
        cell::{
            AccessId, AccessStorage, CellId, CellObject, CellPermit, CellReturn, CellSlot,
            Error as CellError, MaintenanceMode, MaintenanceObservation, MaintenancePhase,
        },
        flat::{
            self, Flat, FlatObject, FlatObjectSlot, FlatPermit, FlatRight, FlatSlot, HeldAt,
            HoldingOperation, HoldingRequest, HoldingRequestId, HoldingResult, HoldingStorage,
            MaintenanceOutcome, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
            MaintenanceResult, MaintenanceSlice, MaintenanceZero,
        },
        pend::{HoldingAccess, HoldingSlot, PendPool, RootSupply, initial::InitialSpend},
        room::Occupancy,
        sign::{WaitOutcome, WaitResult},
        unit::End,
    },
    cross::{
        execution::Error,
        park::{self as execution, WaitProgress, WaitSet, WaitSource},
    },
    metal::{
        memory::allocator::treaty::{AllocationConstruction, AllocationId, Allowance},
        platform::boot::treaty::write,
        sync::treaty::{TurnLock, TurnMode::Fast},
    },
};
use limen_treaty::model::{ByteOffset, ByteRange, PageCount, PageOffset, PageSize, PhysicalRange};

#[path = "../../ordinary_ram/allocation.rs"]
mod allocation;
#[path = "../../ordinary_ram/authority.rs"]
mod cell_authority;
#[path = "../../flat/native_authority.rs"]
mod flat_authority;

use super::{dispatch, finish, memory::mapped};

static SET: WaitSet<1, 2> = WaitSet::new();
static INPUT: TurnLock<Option<(Interest, Result<WaitResult, Error>)>> = TurnLock::new(None);
static SPENDING: InitialSpend = InitialSpend::for_cells();
static CONSTRUCTION: AllocationConstruction = AllocationConstruction::new();
static PHYSICAL_GRANT: HoldingSlot<CellPermit> = HoldingSlot::new();
static RETURN: CellReturn = CellReturn::new();
static CELL_OBJECT: ObjectSlot<CellObject> = ObjectSlot::new();
static CLOSED: CageStorage = CageStorage::new();
static OBJECT: FlatObjectSlot = FlatObjectSlot::new();
static HOLDING: HoldingRequest = HoldingRequest::new();
static MAINTENANCE: MaintenanceRequest = MaintenanceRequest::new();
static ZERO: MaintenanceZero = MaintenanceZero::new();
static GRANTS: [HoldingSlot<FlatPermit>; 4] = [const { HoldingSlot::new() }; 4];
static mut CELL: MaybeUninit<CellSlot> = MaybeUninit::uninit();
static mut ACCESSES: AccessStorage<1> = AccessStorage::new();
static mut FLAT: MaybeUninit<FlatSlot> = MaybeUninit::uninit();
static mut HOLDINGS: HoldingStorage<1> = HoldingStorage::new();

#[derive(Clone, Copy)]
enum Interest {
    Holding(HoldingRequestId),
    Quiescence(MaintenanceObservation, Option<MaintenanceRequestId>),
    Maintenance(MaintenanceRequestId),
}

fn wait(current: &mut Current) -> u64 {
    let (interest, expected) = INPUT.acquire(|input| input.take().unwrap()).unwrap();
    let result = unsafe {
        match interest {
            Interest::Holding(request) => {
                current.wait_any(&SET, &[WaitSource::FlatHolding(request)])
            }
            Interest::Quiescence(observation, Some(request)) => current.wait_any(
                &SET,
                &[
                    WaitSource::CellQuiescent(observation),
                    WaitSource::FlatMaintenance(request),
                ],
            ),
            Interest::Quiescence(observation, None) => {
                current.wait_any(&SET, &[WaitSource::CellQuiescent(observation)])
            }
            Interest::Maintenance(request) => {
                current.wait_any(&SET, &[WaitSource::FlatMaintenance(request)])
            }
        }
    };
    assert_eq!(result, expected);
    80
}

fn enter(runtime: &Resident, interest: Interest, expected: Result<WaitResult, Error>) -> Occupancy {
    INPUT
        .acquire(|input| assert!(input.replace((interest, expected)).is_none()))
        .unwrap();
    let unit = unsafe { limen_server::cross::founding::create(&runtime.units, wait) }.unwrap();
    admission::submit(&runtime.units, &runtime.room, unit).unwrap();
    dispatch(unit)
}

fn result(outcome: WaitOutcome) -> Result<WaitResult, Error> {
    Ok(WaitResult {
        outcome,
        source: Some(0),
    })
}

fn step(runtime: &Resident) -> WaitProgress {
    execution::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        &SET,
        NonZeroUsize::new(2).unwrap(),
    )
    .unwrap()
}

fn quiet(runtime: &Resident) {
    assert_eq!(
        step(runtime),
        WaitProgress {
            settled: 0,
            recheck: false
        }
    );
}

fn selected(runtime: &Resident) {
    assert_eq!(
        step(runtime),
        WaitProgress {
            settled: 0,
            recheck: true
        }
    );
}

fn reap(runtime: &Resident, ended: Occupancy) {
    finish(ended.unit(), ended, 80);
    assert_eq!(
        runtime.units.reap(ended.unit()),
        Ok(End::Returned { value: 80 })
    );
}

fn depart(runtime: &Resident, leaving: Occupancy) {
    occupancy_leave::vacate(&runtime.units, &runtime.room, &runtime.dispatchers, leaving).unwrap();
    assert_eq!(
        step(runtime),
        WaitProgress {
            settled: 1,
            recheck: false
        }
    );
    reap(runtime, dispatch(leaving.unit()));
}

fn synchronize(
    flat: &Flat,
    held: flat::HeldAt,
    round: limen_server::basis::cell::MaintenanceId,
    after: Option<AccessId>,
) {
    for _ in 0..5 {
        let phase = unsafe { flat.advance_maintenance(held, round, Fast) }.unwrap();
        if phase == (MaintenancePhase::Quiescent { after }) {
            return;
        }
    }
    panic!("the original Cell did not synchronize");
}

// Keep the complete original Cell publication and rollback frame separate
// from the dispatcher and maintenance scenarios on the funded runtime stack.
#[inline(never)]
fn publish_cell(
    cell: &'static CellSlot,
    allowance: &Allowance,
    physical: PhysicalRange,
    home: &CageOwner,
) -> (Published<CellObject>, CellId, AllocationId) {
    let (material, spending, spending_revoker) =
        unsafe { allocation::allocate(allowance, physical, mapped, &SPENDING, &CONSTRUCTION) };
    let allocation = material.id();
    let private = cell
        .create_private(spending, material, Fast)
        .map_err(|(_, error)| error)
        .unwrap();
    let id = private.id();
    spending_revoker.revoke().unwrap();
    spending.release().unwrap();

    let closed = CLOSED.create().unwrap();
    closed.begin_close().unwrap();
    let (private, error) = private
        .publish_in(closed.directory(), &CELL_OBJECT, &RETURN, Fast)
        .err()
        .unwrap();
    assert_eq!(error, CellError::Cage(cage::Error::Shutting));
    assert_eq!(RETURN.reservation(), Ok(None));
    assert_eq!(private.id(), id);
    let shared = private
        .publish_in(home.directory(), &CELL_OBJECT, &RETURN, Fast)
        .map_err(|(_, error)| error)
        .unwrap();
    assert!(CELL_OBJECT.returned().unwrap().is_none());
    assert_eq!(RETURN.reservation(), Ok(Some(id)));
    assert_eq!(RETURN.observe(), Ok(None));
    let first = shared.publication_id();
    shared.revoke(Fast).unwrap();
    assert_eq!(shared.advance(Fast).unwrap(), ObjectProgress::Detached);
    let returned = CELL_OBJECT.returned().unwrap().unwrap();
    let object = returned.take().unwrap();
    assert_eq!(object.id(), id);
    let private = object.into_private(Fast).ok().unwrap();
    assert_eq!(RETURN.reservation(), Ok(None));
    assert_eq!(private.id(), id);
    returned.retire(Fast).unwrap();
    let shared = private
        .publish_in(home.directory(), &CELL_OBJECT, &RETURN, Fast)
        .map_err(|(_, error)| error)
        .unwrap();
    assert!(first != shared.publication_id());
    assert_eq!(RETURN.reservation(), Ok(Some(id)));
    (shared, id, allocation)
}

struct Fixture {
    flat: Flat,
    flat_object: Published<FlatObject>,
    object: Published<CellObject>,
    cell: CellId,
    allocation: AllocationId,
    grants: [HoldingAccess<FlatPermit>; 4],
}

// Keep slot construction and grant publication off the resident wait frames.
#[inline(never)]
fn publish_fixture(
    allowance: &Allowance,
    physical: PhysicalRange,
    home: &CageOwner,
    supply: &'static PendPool<FlatPermit>,
) -> Fixture {
    let (slot, cell) = unsafe {
        (
            (&mut *(&raw mut FLAT)).write(FlatSlot::new(&mut *(&raw mut HOLDINGS)).unwrap()),
            (&mut *(&raw mut CELL))
                .write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap()),
        )
    };
    let (object, cell, allocation) = publish_cell(cell, allowance, physical, home);
    let pages = PageCount::new(1);
    let at = PageOffset::new(0);
    let range = at.range(pages).unwrap();
    let (flat, issuer, flat_object) = slot
        .publish_in(
            home.directory(),
            &OBJECT,
            pages,
            PageSize::new(4096).unwrap(),
            Fast,
        )
        .unwrap();
    let rights = [
        FlatRight::Hold,
        FlatRight::Maintain,
        FlatRight::Maintain,
        FlatRight::Release,
    ];
    let grants = core::array::from_fn(|index| {
        issuer
            .issue(
                &flat,
                RootSupply::new(supply, &GRANTS[index]),
                range,
                rights[index],
                Fast,
            )
            .unwrap()
            .0
    });
    Fixture {
        flat,
        flat_object,
        object,
        cell,
        allocation,
        grants,
    }
}

#[inline(never)]
fn return_cell(fixture: &Fixture, held: HeldAt, physical: PhysicalRange) {
    let custody = retire_publication(&fixture.object, fixture.cell);
    let returning = custody.placed_return().unwrap();
    release_holding(&fixture.flat, held, fixture.grants[3], returning);
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(returning.observe(), Ok(Some(fixture.cell)));
    let mut retired = None;
    unsafe { returning.retire(fixture.cell, &mut retired, Fast) }.unwrap();
    let mut returned = None;
    unsafe { retired.unwrap().begin_return(&mut returned) }
        .ok()
        .unwrap();
    let returned = returned.unwrap();
    let original = returned.finish(Fast).unwrap();
    assert_eq!(original.allocation, fixture.allocation);
    assert_eq!(original.physical, physical);
    returned.acknowledge().unwrap();
}

#[inline(never)]
fn close_flat(fixture: &Fixture, home: &CageOwner, supply: &'static PendPool<FlatPermit>) {
    home.begin_close().unwrap();
    for _ in 0..32 {
        if home.advance_close(Fast).unwrap() == CloseProgress::Retired {
            break;
        }
    }
    let returned = OBJECT.returned().unwrap().unwrap();
    let (original, delete) = returned.take().unwrap().into_parts();
    assert_eq!(original.id(), fixture.flat.id());
    for grant in fixture.grants {
        grant.release().unwrap();
        flat_authority::root(supply, &fixture.flat_object, grant.pend_id())
            .reclaim(Fast)
            .unwrap();
    }
    returned.retire(Fast).unwrap();
    original.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        fixture.flat.advance_retirement(delete, Fast),
        Ok(flat::RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
}

#[inline(never)]
pub(super) fn check(
    runtime: &'static Resident,
    allowance: &Allowance,
    physical: PhysicalRange,
    home: &CageOwner,
    supply: &'static PendPool<CellPermit>,
    flat_supply: &'static PendPool<FlatPermit>,
) {
    let before = allowance.balance().unwrap();
    let fixture = publish_fixture(allowance, physical, home, flat_supply);
    let [hold, current, successor, _] = fixture.grants;
    let held = check_holding(
        runtime,
        &fixture.flat,
        PageOffset::new(0),
        &fixture.object,
        fixture.cell,
        hold,
    );
    check_maintenance(
        runtime,
        &fixture.flat,
        &fixture.object,
        held,
        current,
        successor,
        supply,
    );
    return_cell(&fixture, held, physical);
    assert_eq!(allowance.balance(), Ok(before));
    close_flat(&fixture, home, flat_supply);
    write(
        "PASS sign-flat-cell receipt=1 cancellation=1 reuse=1 quiescence=2 after=1 loser=1 refund=1\n",
    );
}

// The shared object can detach independently of the actual Flat holding.
#[inline(never)]
fn retire_publication(object: &Published<CellObject>, cell: CellId) -> CellObject {
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = CELL_OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    assert!(core::ptr::eq(custody.placed_return().unwrap(), &RETURN));
    assert_eq!(RETURN.reservation(), Ok(Some(cell)));
    returned.retire(Fast).unwrap();
    custody
}

#[inline(never)]
fn check_holding(
    runtime: &Resident,
    flat: &Flat,
    at: PageOffset,
    object: &Published<CellObject>,
    cell: CellId,
    hold: HoldingAccess<FlatPermit>,
) -> HeldAt {
    let operation = HoldingOperation::HoldShared {
        target: flat.id(),
        at,
        hold: hold.reference(),
        publication: object.publication_id(),
        cell,
    };
    let ticket = HOLDING.prepare(operation, Fast).unwrap();
    let original = enter(
        runtime,
        Interest::Holding(ticket),
        result(WaitOutcome::Event),
    );
    quiet(runtime);
    let held = flat
        .hold_shared(at, object, cell, hold, ticket, Fast)
        .unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Held(held));
    assert_eq!(ticket.acknowledge(receipt), Err(flat::Error::Conflict));
    selected(runtime);
    ticket.acknowledge(receipt).unwrap();
    depart(runtime, original);

    let cancelled = HOLDING.prepare(operation, Fast).unwrap();
    let original = enter(
        runtime,
        Interest::Holding(cancelled),
        result(WaitOutcome::SourceShut),
    );
    cancelled.cancel().unwrap();
    assert_eq!(HOLDING.prepare(operation, Fast), Err(flat::Error::Conflict));
    selected(runtime);
    let newer = HOLDING.prepare(operation, Fast).unwrap();
    assert_ne!(newer, cancelled);
    depart(runtime, original);
    reap(
        runtime,
        enter(runtime, Interest::Holding(cancelled), Err(Error::Gone)),
    );
    newer.cancel().unwrap();

    held
}

#[inline(never)]
fn check_maintenance(
    runtime: &Resident,
    flat: &Flat,
    object: &Published<CellObject>,
    held: HeldAt,
    current: HoldingAccess<FlatPermit>,
    successor: HoldingAccess<FlatPermit>,
    supply: &'static PendPool<CellPermit>,
) {
    let ticket = flat
        .prepare_maintenance(
            held,
            MaintenanceMode::ReadWrite,
            current,
            successor.reference(),
            &MAINTENANCE,
            Fast,
        )
        .unwrap();
    flat.accept_maintenance(held, ticket, successor, Fast)
        .unwrap();
    let round = flat.begin_maintenance(held, ticket, current, Fast).unwrap();
    let initial = flat.observe_quiescence(held, round, None, Fast).unwrap();
    let original = enter(
        runtime,
        Interest::Quiescence(initial, Some(ticket)),
        result(WaitOutcome::Event),
    );
    quiet(runtime);
    synchronize(flat, held, round, None);
    selected(runtime);
    depart(runtime, original);
    assert_eq!(flat.inspect(held.start).unwrap().unwrap().held, held);
    assert_eq!(
        flat.maintenance_phase(held, round, Fast),
        Ok(MaintenancePhase::Quiescent { after: None })
    );

    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(8)).unwrap();
    let (physical, revoker) = object
        .issue_access(
            RootSupply::new(supply, &PHYSICAL_GRANT),
            bytes,
            ZERO.access_request(round),
            Fast,
        )
        .unwrap();
    let access = flat
        .prepare_zero(
            MaintenanceSlice {
                held,
                round,
                after: None,
                control: current,
                authority: physical,
                range: bytes,
            },
            &ZERO,
            Fast,
        )
        .unwrap();
    reap(
        runtime,
        enter(
            runtime,
            Interest::Quiescence(initial, None),
            result(WaitOutcome::SourceShut),
        ),
    );
    let after = flat
        .observe_quiescence(held, round, Some(access), Fast)
        .unwrap();
    let original = enter(
        runtime,
        Interest::Quiescence(after, None),
        result(WaitOutcome::Event),
    );
    quiet(runtime);
    flat.cancel_zero(held, round, access, &ZERO, Fast).unwrap();
    quiet(runtime);
    assert_eq!(
        ZERO.receipt(access),
        Ok(Some(MaintenanceOutcome::Cancelled))
    );
    ZERO.acknowledge(access).unwrap();
    revoker.revoke().unwrap();
    physical.release().unwrap();
    cell_authority::root(supply, object, physical.pend_id())
        .reclaim(Fast)
        .unwrap();
    synchronize(flat, held, round, Some(access));
    selected(runtime);
    depart(runtime, original);

    let original = enter(
        runtime,
        Interest::Maintenance(ticket),
        result(WaitOutcome::Event),
    );
    quiet(runtime);
    flat.open_maintained(held, round, Some(access), ticket, current, Fast)
        .unwrap();
    let MaintenanceRequestState::Done(receipt) = ticket.observe().unwrap() else {
        panic!("missing original maintenance receipt");
    };
    assert_eq!(receipt.result, MaintenanceResult::Opened);
    assert_eq!(ticket.acknowledge(receipt), Err(flat::Error::Conflict));
    selected(runtime);
    ticket.acknowledge(receipt).unwrap();
    depart(runtime, original);
    reap(
        runtime,
        enter(
            runtime,
            Interest::Quiescence(after, None),
            result(WaitOutcome::SourceShut),
        ),
    );
}

fn release_holding(
    flat: &Flat,
    held: HeldAt,
    release: HoldingAccess<FlatPermit>,
    returning: &'static CellReturn,
) {
    let ticket = HOLDING
        .prepare(
            HoldingOperation::Release {
                source: held,
                release: release.reference(),
                receiver: returning,
            },
            Fast,
        )
        .unwrap();
    flat.release(held, returning, release, ticket, Fast)
        .unwrap();
    ticket
        .acknowledge(ticket.receipt().unwrap().unwrap())
        .unwrap();
}
