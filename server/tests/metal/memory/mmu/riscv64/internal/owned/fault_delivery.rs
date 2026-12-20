//! A stopped Unit produces a typed Copy message. The receiver and queue owner
//! can take over independently of the producer and its original PUSH receipt.
use super::*;
use core::arch::naked_asm;
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::custody::internal::DeckSlot;
use limen_server::cross::occupancy::Error as OccupancyError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use {
    limen_server::{
        basis::{
            mapping::delivery,
            room::Occupancy,
            unit::{
                End, ExecutionCause, ExecutionFault, FaultReason, Lifecycle, UnitId,
                fault::FaultSlot,
            },
        },
        cross::fault::{self as fault_protocol, Stopped},
        utils::sync::treaty::TurnLock,
    },
    metal::processor::treaty::{PageFaultCause, PageFaultOrigin},
};

type Permit = pend::HoldingAccess<mapping::DeckPermit>;
static ORIGINAL: FaultSlot = FaultSlot::new();
static LAST_DELIVERED: TurnLock<Option<UnitId>> = TurnLock::new(None);
static EXPECTED_TAIL: TurnLock<Option<u64>> = TurnLock::new(None);
static WRITE_BEFORE_FAULT: TurnLock<Option<(u64, u64)>> = TurnLock::new(None);
static INPUT: TurnLock<Option<(Permit, mapping::SpanId, u64)>> = TurnLock::new(None);
static LEAVE: TurnLock<Option<Occupancy>> = TurnLock::new(None);
static RESULT: TurnLock<Option<Result<mapping::RecoveryAttempt, fault_protocol::Error>>> =
    TurnLock::new(None);
static SHORT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static LIMIT: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static USER_SPAN: TurnLock<Option<mapping::SpanId>> = TurnLock::new(None);
static USER_CAGE: CageStorage = CageStorage::new();
static USER_OWNER: TurnLock<Option<cage::CageOwner>> = TurnLock::new(None);
static PAGEABLE_CALL: TurnLock<Option<PageableCall>> = TurnLock::new(None);
type RouteGrant = limen_server::units::request::Grant;

struct PageableCall {
    provider: limen_server::units::execution::ExecutionProvider,
    route: limen_server::units::request::RouteAccess,
    issuer: cage::CageOwner,
    caller: cage::CageOwner,
    handles: [cage::LocalHandle; 2],
    unit: UnitId,
    records: &'static PendPool<RouteGrant>,
}

fn dispatch(exec: &'static Resident, unit: UnitId) {
    let call = occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
        .unwrap()
        .unwrap();
    assert_eq!(call.unit(), unit);
    occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, call).unwrap();
}

impl PageableCall {
    fn start(
        exec: &'static Resident,
        slot: &DeckSlot,
        deck: mapping::DeckId,
        permit: Permit,
        records: &'static PendPool<RouteGrant>,
    ) -> Self {
        use limen_server::{
            units::request::{ReceiptRights, RouteSlot},
            units::{execution::ExecutionProvider, request::RouteTarget},
        };
        static ISSUER: CageStorage = CageStorage::new();
        static CALLER: CageStorage = CageStorage::new();
        static ROUTE: RouteSlot = RouteSlot::new();

        let issuer = ISSUER.create().unwrap();
        let caller = CALLER.create().unwrap();
        let unit = unsafe {
            limen_server::cross::founding::create_user_local(
                &exec.units,
                limen_server::entry::hook::user(super::user::pageable_call_entry()),
                slot.execution_binding(deck).unwrap(),
                permit,
                caller.reference(),
            )
        }
        .unwrap();
        let provider = ExecutionProvider::new(&exec.units).unwrap();
        let receive = caller.reserve_initial(2).unwrap();
        let route = provider
            .routes()
            .open(
                &issuer,
                &ROUTE,
                records,
                RouteTarget {
                    unit,
                    cage: &caller,
                    receive,
                    rights: ReceiptRights::FULL,
                },
                Fast,
            )
            .unwrap();
        let delivered = caller.receipts().initial_result(receive).unwrap().unwrap();
        caller.receipts().forget(receive).unwrap();
        let [route_slot, receipt_slot] = delivered.as_slice().try_into().unwrap();
        let wire = |handle| caller.expose_handle(handle).unwrap().word();
        super::routed::configure_pageable_calls(
            wire(route_slot),
            wire(receipt_slot),
            route.id().words(),
        );

        admission::submit(&exec.units, &exec.room, unit).unwrap();
        dispatch(exec, unit);
        if exec.units.lifecycle(unit) == Ok(Lifecycle::Ending) {
            ending::finish_end(&exec.units, &exec.room, unit).unwrap();
            panic!(
                "pageable call ended before publication: {:?}",
                exec.units.lifecycle(unit)
            );
        }
        assert_eq!(
            provider.service_call(&route, &exec.room, &exec.dispatchers),
            Ok(true)
        );
        // The first output was delivered. This time the saved continuation
        // appoints the same address before its mapping is withdrawn.
        dispatch(exec, unit);
        Self {
            provider,
            route,
            issuer,
            caller,
            handles: [route_slot, receipt_slot],
            unit,
            records,
        }
    }

    fn finish(self, exec: &'static Resident) {
        use cage::ObjectProgress;
        use limen_server::{
            basis::pend::{RecordCursor, RecordDiscovery},
            cross::holding::CageSource,
        };
        assert_eq!(
            self.provider
                .service_call(&self.route, &exec.room, &exec.dispatchers),
            Ok(true)
        );
        assert_eq!(
            self.provider
                .service_call(&self.route, &exec.room, &exec.dispatchers),
            Ok(false)
        );
        dispatch(exec, self.unit);
        // The guest required Address, verified the replacement was untouched,
        // then recovered the retained body at that address and forgot it.
        finish(exec, self.unit, End::Returned { value: 0x759 });
        let source = CageSource::from_owner(&self.caller);
        for handle in self.handles {
            source.release(handle, Fast).unwrap();
        }
        self.route.revoke(Fast).unwrap();
        assert!((0..16).any(|_| self.route.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        for _ in 0..2 {
            let RecordDiscovery::Found(root) = self
                .route
                .discover_root(self.records, &mut cursor, 64)
                .unwrap()
            else {
                panic!("missing original route root");
            };
            root.reclaim(Fast).unwrap();
        }
        self.route.retire(Fast).unwrap();
        for cage in [self.issuer, self.caller] {
            cage.begin_close().unwrap();
            assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UserAccess {
    Read,
    Write,
}

impl UserAccess {
    fn image(self) -> metal::processor::treaty::user::Image {
        match self {
            Self::Read => super::user::pager_image(),
            Self::Write => super::user::pager_writer(),
        }
    }

    fn fault(self) -> (PageFaultCause, u64, u64) {
        match self {
            Self::Read => (PageFaultCause::Load, super::user::pager_load(), 0x4000_7008),
            Self::Write => (
                PageFaultCause::Store,
                super::user::pager_store(),
                0x4000_71e0,
            ),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Delivery {
    Copy,
    Grant,
    Initial,
}

/// Keep the recovered View live throughout. Each group returns its resources
/// and confirms the idle hart still runs Bare before handing off to the next.
pub(super) fn check_deliveries(
    deck: mapping::DeckId,
    permit: Permit,
    supplies: super::ServiceSupplies,
) {
    for group in [Delivery::Copy, Delivery::Grant, Delivery::Initial] {
        smp::fault_work(Step::Delivery(deck, permit, supplies, group));
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Step {
    Start(
        &'static NestStorage,
        mapping::DeckId,
        Permit,
        mapping::SpanId,
        u64,
    ),
    ReserveUser(
        mapping::DeckId,
        limen_treaty::model::NestRange,
        pend::HoldingAccess<NestReserve>,
        usize,
    ),
    StartUser(mapping::DeckId, Permit, mapping::SpanId, UserAccess),
    StartPageableCall(mapping::DeckId, Permit, &'static PendPool<RouteGrant>),
    FinishPageableCall,
    Delivery(mapping::DeckId, Permit, super::ServiceSupplies, Delivery),
    StartWriter(
        &'static NestStorage,
        mapping::DeckId,
        Permit,
        mapping::SpanId,
        u64,
        u64,
        u64,
    ),
    Refault,
    Deliver,
    Park,
    Redeliver,
    Expire,
    Wake(bool),
    Resume(Option<u64>),
    Cancel,
    ParkAndCancel,
    End(Option<FaultReason>),
    EndSourceShut,
    RejectDelivery(FaultReason),
}
unsafe extern "C" {
    static n14_delivery_load: u8;
    static n14_delivery_end: u8;
}
#[unsafe(naked)]
unsafe extern "C" fn read(address: u64) -> u64 {
    naked_asm!(
        ".global n14_delivery_load",
        "n14_delivery_load: ld a0,0(a0)",
        ".global n14_delivery_end",
        "n14_delivery_end: ret"
    );
}
fn run(current: &mut Current) -> u64 {
    let (permit, span, address) = INPUT.acquire(|s| s.take().unwrap()).unwrap();
    let clock = smp::fault_clock();
    let ticks = if SHORT.load(core::sync::atomic::Ordering::Relaxed) {
        clock.frequency().get() / 4
    } else {
        4 * clock.frequency().get()
    };
    let count = clock.sample().unwrap().count() + ticks;
    LIMIT.store(count, core::sync::atomic::Ordering::Relaxed);
    current
        .bind_fault_source(
            &ORIGINAL,
            span,
            permit,
            smp::fault_sign(),
            clock.deadline(count),
        )
        .unwrap();
    if let Some((value, sentinel)) = WRITE_BEFORE_FAULT.acquire(|s| s.take()).unwrap() {
        unsafe {
            (address as *mut u64).write_volatile(value);
            ((address + super::PAGE - 16) as *mut u64).write_volatile(sentinel);
        }
        current.yield_now().unwrap();
    }
    unsafe {
        current
            .allow_page_fault_in(
                (&raw const n14_delivery_load).addr()..(&raw const n14_delivery_end).addr(),
            )
            .unwrap();
        let value = read(address);
        // The actual instruction returned on this Unit's stack. Its restored
        // occupancy retains the original request until its native departure.
        assert_eq!(
            ORIGINAL.restoring().unwrap(),
            Some(current.occupancy().unwrap())
        );
        assert!(ORIGINAL.request_for(current.id()).unwrap().is_some());
        if let Some(sentinel) = EXPECTED_TAIL.acquire(|s| s.take()).unwrap() {
            assert_eq!(
                ((address + super::PAGE - 16) as *const u64).read_volatile(),
                sentinel
            );
        }
        value
    }
}
fn start(
    exec: &'static Resident,
    slot: &DeckSlot,
    nest: &'static NestStorage,
    deck: mapping::DeckId,
    permit: Permit,
    span: mapping::SpanId,
    address: u64,
) {
    assert!(nest.observe_deck(deck).unwrap().custody.is_some());
    INPUT
        .acquire(|s| assert!(s.replace((permit, span, address)).is_none()))
        .unwrap();
    let unit = unsafe {
        limen_server::cross::founding::create_with_deck_permit(
            &exec.units,
            run,
            slot.execution_binding(deck).unwrap(),
            permit,
            None,
        )
    }
    .unwrap();
    admission::submit(&exec.units, &exec.room, unit).unwrap();
    let leave = occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
        .unwrap()
        .unwrap();
    assert_eq!(leave.unit(), unit);
    LEAVE
        .acquire(|s| assert!(s.replace(leave).is_none()))
        .unwrap();
}

fn fault(reason: FaultReason) -> End {
    End::Faulted(ExecutionFault {
        instruction: None,
        cause: ExecutionCause::Page,
        reason,
    })
}

fn finish(exec: &Resident, unit: UnitId, end: End) {
    assert_eq!(exec.units.lifecycle(unit), Ok(Lifecycle::Ending));
    ending::finish_end(&exec.units, &exec.room, unit).unwrap();
    assert_eq!(exec.units.lifecycle(unit), Ok(Lifecycle::Ended(end)));
    ending::finish_end(&exec.units, &exec.room, unit).unwrap();
    assert_eq!(exec.units.reap(unit), Ok(end));
}

pub(super) fn on_peer(exec: &'static Resident, slot: &DeckSlot, step: Step) {
    match step {
        Step::ReserveUser(deck, range, grant, borrowed) => {
            // The issuing hart keeps this borrowed window alive until the
            // synchronous fault_work hands back the owned Span.
            let window = unsafe {
                &*core::ptr::with_exposed_provenance::<limen_server::basis::hold::RecoveryWindow>(
                    borrowed,
                )
            };
            let span = unsafe {
                slot.reserve_user_recoverable_span(
                    deck,
                    range,
                    grant,
                    window,
                    limen_server::basis::material::Rights::READ_WRITE,
                    Fast,
                )
            }
            .unwrap();
            USER_SPAN
                .acquire(|original| assert!(original.replace(span).is_none()))
                .unwrap();
        }
        Step::StartUser(deck, permit, span, access) => {
            let clock = smp::fault_clock();
            let count = clock.sample().unwrap().count() + 6 * clock.frequency().get();
            let cage = USER_CAGE.create().unwrap();
            let unit = unsafe {
                limen_server::cross::founding::create_user_local_recoverable(
                    &exec.units,
                    limen_server::entry::hook::user(access.image()),
                    slot.execution_binding(deck).unwrap(),
                    permit,
                    cage.reference(),
                    limen_server::cross::founding::UserFaultSource {
                        slot: &ORIGINAL,
                        span,
                        sign: smp::fault_sign(),
                        deadline: clock.deadline(count),
                    },
                )
            }
            .unwrap();
            USER_OWNER
                .acquire(|original| assert!(original.replace(cage).is_none()))
                .unwrap();
            admission::submit(&exec.units, &exec.room, unit).unwrap();
            let leave =
                occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
                    .unwrap()
                    .unwrap();
            assert_eq!(leave.unit(), unit);
            let report = exec.dispatchers.pending_page_fault(leave).unwrap().unwrap();
            assert_eq!(report.origin, PageFaultOrigin::User);
            let (cause, pc, address) = access.fault();
            assert_eq!(
                (report.cause, report.pc.get(), report.address.get()),
                (cause, pc, address)
            );
            LEAVE
                .acquire(|original| assert!(original.replace(leave).is_none()))
                .unwrap();
        }
        Step::StartPageableCall(deck, permit, records) => {
            let call = PageableCall::start(exec, slot, deck, permit, records);
            PAGEABLE_CALL
                .acquire(|state| assert!(state.replace(call).is_none()))
                .unwrap();
        }
        Step::Delivery(deck, permit, supplies, group) => {
            use super::{routed, shared_peers};
            let binding = slot.execution_binding(deck).unwrap();
            let returned = match group {
                Delivery::Copy => {
                    routed::delivery::check(exec, binding, permit, supplies);
                    shared_peers::Step::CopyReturned
                }
                Delivery::Grant => {
                    routed::check_grants(exec, binding, permit, supplies);
                    shared_peers::Step::GrantsReturned
                }
                Delivery::Initial => {
                    routed::check_initial(exec, binding, permit, supplies);
                    shared_peers::Step::CallsReturned
                }
            };
            shared_peers::advance(1, returned);
        }
        Step::FinishPageableCall => PAGEABLE_CALL
            .acquire(Option::take)
            .unwrap()
            .unwrap()
            .finish(exec),
        Step::StartWriter(nest, deck, permit, span, address, value, sentinel) => {
            WRITE_BEFORE_FAULT
                .acquire(|s| assert!(s.replace((value, sentinel)).is_none()))
                .unwrap();
            EXPECTED_TAIL
                .acquire(|s| assert!(s.replace(sentinel).is_none()))
                .unwrap();
            start(exec, slot, nest, deck, permit, span, address);
            let original = LEAVE.acquire(|s| s.unwrap()).unwrap();
            occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, original).unwrap();
        }
        Step::Refault => {
            let prior = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            let next =
                occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
                    .unwrap()
                    .unwrap();
            assert_eq!(next.unit(), prior.unit());
            assert_ne!(next, prior);
            assert!(exec.dispatchers.pending_page_fault(next).unwrap().is_some());
            LEAVE
                .acquire(|s| assert!(s.replace(next).is_none()))
                .unwrap();
        }
        Step::Start(nest, deck, permit, span, address) => {
            start(exec, slot, nest, deck, permit, span, address)
        }
        Step::Deliver => {
            let leave = LEAVE.acquire(|s| s.unwrap()).unwrap();
            let stopped =
                Stopped::discover(&exec.units, &exec.room, &exec.dispatchers, leave).unwrap();
            let r = stopped.deliver_peer(slot, smp::fault_sign(), Fast);
            if let Ok(attempt) = r {
                // Replaying this leave must reuse its notice and cannot
                // reserve another request, holding use or queue cell.
                assert_eq!(
                    stopped.deliver_peer(slot, smp::fault_sign(), Fast),
                    Ok(attempt)
                );
                let previous = LAST_DELIVERED
                    .acquire(|old| old.replace(leave.unit()))
                    .unwrap();
                if let Some(stale) = previous.filter(|old| *old != leave.unit()) {
                    assert_eq!(ORIGINAL.request_for(stale), Ok(None));
                }
                assert_eq!(ORIGINAL.request_for(leave.unit()), Ok(Some(attempt)));
            }
            RESULT.acquire(|s| assert!(s.replace(r).is_none())).unwrap();
        }
        Step::Park => {
            let original = LEAVE.acquire(|s| s.unwrap()).unwrap();
            let stopped =
                Stopped::discover(&exec.units, &exec.room, &exec.dispatchers, original).unwrap();
            let attempt = ORIGINAL.request_for(original.unit()).unwrap().unwrap();
            stopped.arm(smp::fault_sign()).unwrap();
            assert_eq!(ORIGINAL.request_for(original.unit()), Ok(Some(attempt)));
        }
        Step::Redeliver => {
            let original = LEAVE.acquire(|s| s.unwrap()).unwrap();
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            let next = parked.redeliver(smp::fault_sign(), Fast);
            if let Ok(successor) = next {
                // This observation still names the previous attempt.
                assert_eq!(
                    parked.cancel(smp::fault_sign()),
                    Err(fault_protocol::Error::Gone)
                );
                assert_eq!(ORIGINAL.request(), Ok(Some(successor)));
                assert_eq!(ORIGINAL.request_for(original.unit()), Ok(Some(successor)));
            }
            RESULT
                .acquire(|s| assert!(s.replace(next).is_none()))
                .unwrap();
        }
        Step::Expire => {
            let original = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            let clock = smp::fault_clock();
            let deadline = LIMIT.load(core::sync::atomic::Ordering::Relaxed);
            while clock.sample().unwrap().count() < deadline {
                core::hint::spin_loop();
            }
            assert_eq!(
                parked.redeliver(smp::fault_sign(), Fast),
                Err(fault_protocol::Error::Timing)
            );
            parked.expire(smp::fault_sign()).unwrap();
            finish(exec, original.unit(), fault(FaultReason::TimedOut));
        }
        Step::Wake(expected) => {
            let original = LEAVE.acquire(|s| s.unwrap()).unwrap();
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            let sign = smp::fault_sign();
            assert_eq!(parked.wake(sign), Ok(expected));
            if expected {
                // The same wait can observe Ready twice without another
                // registration. Only an Armed wait can replace the attempt.
                let attempt = ORIGINAL.request().unwrap().unwrap();
                assert_eq!(parked.wake(sign), Ok(true));
                assert_eq!(
                    parked.redeliver(sign, Fast),
                    Err(fault_protocol::Error::State)
                );
                assert_eq!(ORIGINAL.request(), Ok(Some(attempt)));
            }
        }
        Step::Resume(expected) => {
            let original = LEAVE.acquire(|s| s.unwrap()).unwrap();
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            assert_eq!(ORIGINAL.restoring(), Ok(None));
            // Both a retained supervisor frame and a User fault on its
            // original stack require the Pager path, even after Ready.
            if expected.is_some() {
                let attempt = ORIGINAL.request().unwrap().unwrap();
                assert_eq!(
                    occupancy_entry::enter(
                        &exec.units,
                        &exec.room,
                        &exec.dispatchers,
                        exec.terminal
                    ),
                    Err(OccupancyError::Unsupported)
                );
                assert_eq!(exec.dispatchers.pending_leave(), Ok(None));
                assert_eq!(ORIGINAL.request(), Ok(Some(attempt)));
            }
            let attempt = ORIGINAL.request_for(original.unit()).unwrap().unwrap();
            let next = parked.resume(&exec.dispatchers, smp::fault_sign()).unwrap();
            assert_eq!(ORIGINAL.request_for(original.unit()), Ok(Some(attempt)));
            assert_eq!(ORIGINAL.restoring(), Ok(None));
            if let Some(value) = expected {
                let next = next.expect("original frame re-entered");
                assert_eq!(next.unit(), original.unit());
                assert_eq!(next.admission(), original.admission());
                assert_eq!(next.processor(), original.processor());
                assert_ne!(next, original);
                // The consumed fault Leave cannot settle the resumed Unit.
                assert_eq!(
                    occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, original),
                    Err(OccupancyError::Gone)
                );
                assert_eq!(exec.dispatchers.pending_leave(), Ok(Some(next)));
                occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, next).unwrap();
                ending::finish_end(&exec.units, &exec.room, next.unit()).unwrap();
                assert_eq!(exec.units.reap(next.unit()), Ok(End::Returned { value }));
                assert_eq!(ORIGINAL.request_for(next.unit()), Ok(None));
                LEAVE.acquire(|s| s.take().unwrap()).unwrap();
                if let Some(cage) = USER_OWNER.acquire(Option::take).unwrap() {
                    cage.begin_close().unwrap();
                    assert!(
                        (0..16)
                            .any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired)
                    );
                }
            } else {
                assert!(next.is_none());
            }
        }
        Step::Cancel => {
            let original = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            parked.cancel(smp::fault_sign()).unwrap();
            finish(exec, original.unit(), End::Cancelled);
        }
        Step::ParkAndCancel => {
            let original = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            let stopped =
                Stopped::discover(&exec.units, &exec.room, &exec.dispatchers, original).unwrap();
            assert!(
                exec.dispatchers
                    .pending_page_fault(original)
                    .unwrap()
                    .is_some()
            );
            let sign = smp::fault_sign();
            let foreign = limen_server::basis::sign::Sign::<1, Occupancy>::new(smp::fault_clock());
            assert_eq!(stopped.arm(&foreign), Err(fault_protocol::Error::Timing));
            stopped.arm(sign).unwrap();
            assert_eq!(stopped.arm(sign), Err(fault_protocol::Error::Gone));
            assert!(
                exec.dispatchers
                    .pending_page_fault(original)
                    .unwrap()
                    .is_none()
            );
            assert!(
                occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
                    .unwrap()
                    .is_none()
            );
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            assert_eq!(parked.cancel(&foreign), Err(fault_protocol::Error::Timing));
            assert_eq!(parked.expire(sign), Err(fault_protocol::Error::Timing));
            assert_eq!(
                parked.end_source_shut(sign),
                Err(fault_protocol::Error::Busy)
            );
            parked.cancel(sign).unwrap();
            finish(exec, original.unit(), End::Cancelled);
            assert_eq!(ORIGINAL.request(), Ok(None));
        }
        Step::EndSourceShut => {
            let original = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            let parked =
                fault_protocol::Parked::discover(&exec.units, &exec.room, original.unit()).unwrap();
            parked.end_source_shut(smp::fault_sign()).unwrap();
            finish(exec, original.unit(), fault(FaultReason::SourceShut));
        }
        Step::RejectDelivery(reason) => {
            let leave = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            let stopped =
                Stopped::discover(&exec.units, &exec.room, &exec.dispatchers, leave).unwrap();
            let clock = smp::fault_clock();
            let foreign = limen_server::basis::sign::Sign::<1, Occupancy>::new(clock);
            assert_eq!(
                stopped.deliver_peer_or_end(slot, &foreign, Fast),
                Err(fault_protocol::Error::Timing)
            );
            assert_eq!(exec.units.lifecycle(leave.unit()), Ok(Lifecycle::Living));
            assert_eq!(exec.dispatchers.pending_leave(), Ok(Some(leave)));
            assert!(
                exec.dispatchers
                    .pending_page_fault(leave)
                    .unwrap()
                    .is_some()
            );
            if reason == FaultReason::TimedOut {
                let deadline = LIMIT.load(core::sync::atomic::Ordering::Relaxed);
                while clock.sample().unwrap().count() < deadline {
                    core::hint::spin_loop();
                }
            }
            assert_eq!(
                stopped.deliver_peer_or_end(slot, smp::fault_sign(), Fast),
                Ok(None)
            );
            finish(exec, leave.unit(), fault(reason));
        }
        Step::End(reason) => {
            let leave = LEAVE.acquire(|s| s.take().unwrap()).unwrap();
            assert!(
                exec.dispatchers
                    .pending_page_fault(leave)
                    .unwrap()
                    .is_some()
            );
            fault_protocol::end_page_fault(&exec.units, &exec.room, &exec.dispatchers, leave)
                .unwrap();
            finish(exec, leave.unit(), reason.map_or(End::Cancelled, fault));
            assert_eq!(ORIGINAL.request(), Ok(None));
        }
    }
}
pub(crate) fn deliver() -> Result<mapping::RecoveryAttempt, fault_protocol::Error> {
    smp::fault_work(Step::Deliver);
    RESULT.acquire(|s| s.take().unwrap()).unwrap()
}

pub(super) fn check_user(
    nest: &'static NestStorage,
    peer: (mapping::DeckId, Permit),
    range: limen_treaty::model::NestRange,
    reserve: pend::HoldingAccess<NestReserve>,
    source: &limen_server::basis::hold::RecoveryWindow,
    supply: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    expected: u64,
    mut publish_and_resume: impl FnMut(
        UserAccess,
        mapping::SpanId,
        mapping::RecoveryAttempt,
        &mut dyn FnMut(),
    ),
) -> mapping::SpanId {
    static mut STORAGE: delivery::Storage<1, 1> = delivery::Storage::new();
    static mut QUEUE: MaybeUninit<delivery::Queue> = MaybeUninit::uninit();
    static PUSH: HoldingSlot<delivery::Push> = HoldingSlot::new();
    static PULL: HoldingSlot<delivery::Pull> = HoldingSlot::new();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: cage::ObjectSlot<delivery::Owner> = cage::ObjectSlot::new();
    let (queue, owner, close) = unsafe {
        (&mut *(&raw mut QUEUE)).write(delivery::Queue::new(&mut *(&raw mut STORAGE)).unwrap())
    }
    .split();
    let home = HOME.create().unwrap();
    let publication = owner
        .publish_in(home.directory(), &OBJECT, Fast)
        .ok()
        .unwrap();
    let (push, revoke) = publication
        .issue_push(RootSupply::new(supply.0, &PUSH), Fast)
        .unwrap();
    let (pull, _) = publication
        .issue_pull(RootSupply::new(supply.1, &PULL), Fast)
        .unwrap();
    smp::fault_work(Step::ReserveUser(
        peer.0,
        range,
        reserve,
        core::ptr::from_ref(source).expose_provenance(),
    ));
    let span = USER_SPAN.acquire(Option::take).unwrap().unwrap();
    nest.configure_fault_route(span, reserve, push, Fast)
        .unwrap();
    let mut previous = None;
    for (access, expected, rights) in [
        (
            UserAccess::Read,
            expected,
            limen_server::basis::material::Rights::READ,
        ),
        (
            UserAccess::Write,
            0x746,
            limen_server::basis::material::Rights::WRITE,
        ),
    ] {
        smp::fault_work(Step::StartUser(peer.0, peer.1, span, access));
        let attempt = deliver().unwrap();
        assert_ne!(Some(attempt), previous);
        let (claim, notice) = queue.claim(pull, Fast).unwrap().unwrap();
        assert_eq!(queue.receive(claim), Ok(notice));
        assert_eq!(notice.attempt(), attempt);
        assert_eq!(notice.target().span, span);
        assert_eq!(notice.target().deck, peer.0);
        let (_, pc, address) = access.fault();
        assert_eq!(
            (
                notice.pc.get(),
                notice.target().address.get(),
                notice.target().access
            ),
            (pc, address, rights)
        );
        smp::fault_work(Step::Park);
        smp::fault_work(Step::Wake(false));
        smp::fault_work(Step::Resume(None));
        publish_and_resume(access, span, attempt, &mut || {
            smp::fault_work(Step::Wake(true));
            smp::fault_work(Step::Resume(Some(expected)));
        });
        assert_eq!(ORIGINAL.request(), Ok(None));
        previous = Some(attempt);
    }
    let sweep = revoke.revoke().unwrap();
    for _ in 0..8 {
        nest.locate(peer.0.nest())
            .advance_revoke(&sweep, Fast)
            .unwrap();
        match nest.settle_fault_route(span, Fast) {
            Ok(()) => break,
            Err(mapping::Error::Busy) => continue,
            result => panic!("original User PUSH discovery: {result:?}"),
        }
    }
    assert_eq!(
        nest.settle_fault_route(span, Fast),
        Err(mapping::Error::Gone)
    );
    close.shut().unwrap();
    close.close_route_at(0, Fast).unwrap();
    assert_eq!(close.drain_at(0), Ok(None));
    let push_id = push.pend_id();
    let pull_id = pull.pend_id();
    push.release().unwrap();
    pull.release().unwrap();
    limen_server::verification::retire_delivery(publication, &OBJECT, supply, &[push_id], pull_id);
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    span
}

pub(super) fn check(
    nest: &'static NestStorage,
    span: mapping::SpanId,
    previous: mapping::SpanId,
    source: pend::HoldingAccess<NestReserve>,
    peer: (mapping::DeckId, Permit),
    page: u64,
    mut publication: impl FnMut(Option<mapping::RecoveryAttempt>, &mut dyn FnMut(bool)),
    expected: u64,
    supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
) {
    static mut STORAGE: delivery::Storage<1, 1> = delivery::Storage::new();
    static mut QUEUE: MaybeUninit<delivery::Queue> = MaybeUninit::uninit();
    static PUSH: HoldingSlot<delivery::Push> = HoldingSlot::new();
    static PULL: HoldingSlot<delivery::Pull> = HoldingSlot::new();
    let (queue, owner, close) = unsafe {
        (&mut *(&raw mut QUEUE)).write(delivery::Queue::new(&mut *(&raw mut STORAGE)).unwrap())
    }
    .split();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: cage::ObjectSlot<delivery::Owner> = cage::ObjectSlot::new();
    let home = HOME.create().unwrap();
    let queue_publication = owner
        .publish_in(home.directory(), &OBJECT, Fast)
        .ok()
        .unwrap();
    let (push, revoker) = queue_publication
        .issue_push(RootSupply::new(supplies.0, &PUSH), Fast)
        .unwrap();
    let (pull, _) = queue_publication
        .issue_pull(RootSupply::new(supplies.1, &PULL), Fast)
        .unwrap();
    let start = Step::Start(nest, peer.0, peer.1, span, page + 8);
    smp::fault_work(start);
    assert_eq!(
        deliver(),
        Err(fault_protocol::Error::Nest(mapping::Error::Shut))
    );
    assert!(queue.claim(pull, Fast).unwrap().is_none());
    nest.configure_fault_route(span, source, push, Fast)
        .unwrap();
    publication(None, &mut |_| {
        assert_eq!(
            deliver(),
            Err(fault_protocol::Error::Nest(mapping::Error::Scope))
        );
        assert!(queue.claim(pull, Fast).unwrap().is_none());
    });
    let first = deliver().unwrap();
    assert_eq!(deliver(), Ok(first));
    let first_deadline = LIMIT.load(core::sync::atomic::Ordering::Relaxed);
    smp::fault_work(Step::ParkAndCancel);
    assert_eq!(
        nest.recovery_decision(first),
        Ok(mapping::RecoveryDecision::Cancelled)
    );
    smp::fault_work(start);
    assert_eq!(
        deliver(),
        Err(fault_protocol::Error::Nest(mapping::Error::Delivery(
            delivery::Error::Capacity
        )))
    );
    // No private publication from the last attempt can replace the full queue.
    smp::fault_work(Step::RejectDelivery(FaultReason::DeliveryUnavailable));
    smp::fault_work(start);
    let (claim, old) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(old.attempt(), first);
    assert_eq!(old.target().deck, peer.0);
    assert_eq!(old.pc.get(), (&raw const n14_delivery_load).addr() as u64);
    assert_eq!(old.target().address.get(), page + 8);
    assert_eq!(old.deadline, first_deadline);
    let bytes = queue.descriptor(claim).unwrap();
    assert_eq!(&bytes[..8], &[1, 13, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        u64::from_le_bytes(bytes[24..32].try_into().unwrap()),
        page + 8
    );
    assert_eq!(
        u64::from_le_bytes(bytes[32..].try_into().unwrap()),
        first_deadline
    );
    assert_eq!(close.claim_at(0), Ok(Some(claim)));
    queue.release_claim(claim).unwrap();
    let (next, same) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_ne!(claim, next);
    assert_eq!(old, same);
    assert_eq!(queue.receive(claim), Err(delivery::Error::Gone));
    assert_eq!(queue.receive(next), Ok(old));
    let other = deliver().unwrap();
    assert_ne!(other, first);
    smp::fault_work(Step::End(None));
    let (claim, notice) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(notice.attempt(), other);
    queue.receive(claim).unwrap();
    for r in [first, other] {
        nest.acknowledge_recovery(r, mapping::RecoveryDecision::Cancelled)
            .unwrap();
    }
    SHORT.store(true, core::sync::atomic::Ordering::Relaxed);
    smp::fault_work(start);
    smp::fault_work(Step::RejectDelivery(FaultReason::TimedOut));
    assert!(queue.claim(pull, Fast).unwrap().is_none());
    smp::fault_work(start);
    let expired = deliver().unwrap();
    smp::fault_work(Step::Park);
    smp::fault_work(Step::Redeliver);
    assert_eq!(
        RESULT.acquire(|s| s.take().unwrap()).unwrap(),
        Err(fault_protocol::Error::Nest(mapping::Error::Delivery(
            delivery::Error::Capacity
        )))
    );
    assert_eq!(ORIGINAL.request(), Ok(Some(expired)));
    let (claim, expired_notice) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(queue.receive(claim), Ok(expired_notice));
    smp::fault_work(Step::Expire);
    nest.acknowledge_recovery(expired, mapping::RecoveryDecision::Cancelled)
        .unwrap();
    SHORT.store(false, core::sync::atomic::Ordering::Relaxed);
    // A Pager may publish before the fault dispatcher has armed its Tock.
    smp::fault_work(start);
    let early = deliver().unwrap();
    let (claim, early_notice) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(queue.receive(claim), Ok(early_notice));
    publication(Some(early), &mut |active| {
        if active {
            smp::fault_work(Step::Park);
            smp::fault_work(Step::Wake(true));
            smp::fault_work(Step::Resume(Some(expected)));
        }
    });
    for withdraw_after_wake in [true, false] {
        smp::fault_work(start);
        let request = deliver().unwrap();
        let (claim, notice) = queue.claim(pull, Fast).unwrap().unwrap();
        assert_eq!(queue.receive(claim), Ok(notice));
        assert_eq!(notice.attempt(), request);
        smp::fault_work(Step::Park);
        smp::fault_work(Step::Wake(false));
        assert_eq!(
            nest.retry_recovery(request, Fast),
            Err(mapping::Error::Scope)
        );
        smp::fault_work(Step::Redeliver);
        let successor = RESULT.acquire(|s| s.take().unwrap().unwrap()).unwrap();
        assert_eq!(successor.request, request.request);
        assert_ne!(successor, request);
        assert_eq!(nest.recovery_decision(request), Err(mapping::Error::Gone));
        let (claim, updated) = queue.claim(pull, Fast).unwrap().unwrap();
        assert_eq!(updated.attempt(), successor);
        assert_eq!(updated.target(), notice.target());
        assert_eq!(updated.occupancy, notice.occupancy);
        assert_eq!(updated.cause, notice.cause);
        assert_eq!(updated.pc, notice.pc);
        assert_eq!(updated.deadline, notice.deadline);
        assert_eq!(queue.receive(claim), Ok(updated));
        publication(Some(successor), &mut |active| {
            if active {
                smp::fault_work(Step::Wake(true));
                if !withdraw_after_wake {
                    smp::fault_work(Step::Resume(Some(expected)));
                }
            } else if withdraw_after_wake {
                smp::fault_work(Step::Resume(None));
                smp::fault_work(Step::Cancel);
            }
        });
    }
    metal::boot::treaty::write(
        "PASS fault-continuation original-leave=1 wait=1 early-expiry-denied=1 cancellation=1 stale-wake-denied=1 original-instruction=1 deadline=1 retry=1 full-preserves-attempt=1 publish-before-arm=1 foreign-sign-denied=1 replay=1 notice-terms=1\n",
    );
    smp::fault_work(Step::Start(nest, peer.0, peer.1, previous, page + 8));
    assert_eq!(deliver(), Err(fault_protocol::Error::Gone));
    assert_eq!(ORIGINAL.request(), Ok(None));
    smp::fault_work(Step::End(Some(FaultReason::SourceShut)));
    let sweep = revoker.revoke().unwrap();
    smp::fault_work(start);
    assert!(deliver().is_err());
    assert_eq!(ORIGINAL.request(), Ok(None));
    smp::fault_work(Step::RejectDelivery(FaultReason::DeliveryUnavailable));
    for _ in 0..8 {
        nest.locate(peer.0.nest())
            .advance_revoke(&sweep, Fast)
            .unwrap();
        match nest.settle_fault_route(span, Fast) {
            Ok(()) => break,
            Err(mapping::Error::Busy) => continue,
            result => panic!("original PUSH discovery: {result:?}"),
        }
    }
    assert_eq!(
        nest.settle_fault_route(span, Fast),
        Err(mapping::Error::Gone)
    );
    close.shut().unwrap();
    close.close_route_at(0, Fast).unwrap();
    assert_eq!(close.drain_at(0), Ok(None));
    push.release().unwrap();
    pull.release().unwrap();
    limen_server::verification::retire_delivery(
        queue_publication,
        &OBJECT,
        supplies,
        &[push.pend_id()],
        pull.pend_id(),
    );
    metal::boot::treaty::write(
        "PASS fault-copy trusted-unit=1 wrong-route=1 stale-span=1 late-publish=1 protect-break=1 full=1 exact-replay=1 claim-takeover=1 revoked-push=1 revoke-discovery=1 descriptor=1 cleanup=1\n",
    );
}
