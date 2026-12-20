//! Two real Units on the peer hart exchange a fault through the prepaid Copy queue.
use super::super::super::{
    fault_delivery::{self, Step},
    internal_view, smp,
};
use super::*;
use core::{
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::custody::internal::Custody;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        mapping::{
            self, DeckId, DeckOperation, DeckPermit, DeckRights, NestReserve, NestStorage,
            RecoveryAddress, RecoveryAttempt, RecoveryDecision, RecoveryInput, delivery,
        },
        sign::WaitOutcome,
    },
    cross::fault,
    utils::sync::treaty::TurnLock,
};
use metal::model::InternalRange;

#[path = "recovery_wait.rs"]
pub(crate) mod waits;
use limen_server::cross::park::NestCondition;
use waits::{Arm, Step as WaitStep};

type Permit = pend::HoldingAccess<DeckPermit>;
static PRIMARY: grip::Palm = grip::Palm::new();
static PEER: grip::Palm = grip::Palm::new();
static RESTORED: grip::Palm = grip::Palm::new();
static WIDEN: grip::Palm = grip::Palm::new();
static INSPECT: HoldingSlot<DeckPermit> = HoldingSlot::new();
static PUSH: HoldingSlot<delivery::Push> = HoldingSlot::new();
static PULL: HoldingSlot<delivery::Pull> = HoldingSlot::new();
static QUEUE_OBJECT: ObjectSlot<delivery::Owner> = ObjectSlot::new();
pub(super) const CLIENT_TAIL: u64 = 0x4a82_5916_e078_d3bc;

#[derive(Clone, Copy)]
struct Route {
    nest: &'static NestStorage,
    queue: &'static delivery::Queue,
    pull: pend::HoldingAccess<delivery::Pull>,
    deck: DeckId,
    qualification: mapping::QualificationId,
    permit: Permit,
    span: SpanId,
    address: u64,
}
pub(super) struct Eviction {
    route: Route,
    close: delivery::Close,
    publication: delivery::PublishedQueue,
    supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    push: pend::HoldingAccess<delivery::Push>,
    second: mapping::ViewId,
    original: RecoveryAttempt,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn start(
    nest: &'static NestStorage,
    owner: &mut Custody<'_, '_>,
    pager: Permit,
    observer: Permit,
    peer: (DeckId, Permit),
    reserve: pend::HoldingAccess<NestReserve>,
    window: &hold::RecoveryWindow,
    fill: &recovery_fill::Fill<'_>,
    held: HeldAt,
    publication: Publication,
    grants: NativeGrants,
    domain: InternalRange,
    address: u64,
    deck_supply: &'static PendPool<DeckPermit>,
    delivery_supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
) -> (Eviction, NativeView) {
    static mut STORAGE: delivery::Storage<1, 1> = delivery::Storage::new();
    static mut QUEUE: MaybeUninit<delivery::Queue> = MaybeUninit::uninit();
    let (queue, queue_owner, close) = unsafe {
        (&mut *(&raw mut QUEUE))
            .write(delivery::Queue::new(&mut *(&raw mut STORAGE)).unwrap())
            .split()
    };
    static HOME: CageStorage = CageStorage::new();
    let home = HOME.create().unwrap();
    let queue_publication = queue_owner
        .publish_in(home.directory(), &QUEUE_OBJECT, Fast)
        .ok()
        .unwrap();
    let (push, _) = queue_publication
        .issue_push(RootSupply::new(delivery_supplies.0, &PUSH), Fast)
        .unwrap();
    let (pull, _) = queue_publication
        .issue_pull(RootSupply::new(delivery_supplies.1, &PULL), Fast)
        .unwrap();
    // Permanent closure of an already parked original span is independently
    // observable before the reservation is recycled for another Unit.
    let closing = owner
        .reserve_recoverable_span(
            limen_server::basis::nest::logical_range(domain),
            reserve,
            window,
            Rights::READ_WRITE,
            Fast,
        )
        .unwrap();
    nest.configure_fault_route(closing, reserve, push, Fast)
        .unwrap();
    smp::fault_work(Step::Start(nest, peer.0, peer.1, closing, address + 8));
    let original = fault_delivery::deliver().unwrap();
    smp::fault_work(Step::Park);
    owner.nest().begin_release_span(closing).unwrap();
    smp::fault_work(Step::EndSourceShut);
    let (claim, notice) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(queue.receive(claim), Ok(notice));
    assert_eq!(notice.attempt(), original);
    nest.acknowledge_recovery(original, RecoveryDecision::Cancelled)
        .unwrap();
    assert_eq!(
        owner.finish_release_span(closing),
        Err(mapping::Error::Busy)
    );
    owner.finish_release_span(closing).unwrap();
    let previous = owner
        .reserve_recoverable_span(
            limen_server::basis::nest::logical_range(domain),
            reserve,
            window,
            Rights::READ_WRITE,
            Fast,
        )
        .unwrap();
    nest.configure_fault_route(previous, reserve, push, Fast)
        .unwrap();
    smp::fault_work(Step::Start(nest, peer.0, peer.1, previous, address + 8));
    owner.nest().begin_release_span(previous).unwrap();
    // The first pass detaches the Copy PUSH. The second returns the source.
    assert_eq!(
        owner.finish_release_span(previous),
        Err(mapping::Error::Busy)
    );
    owner.finish_release_span(previous).unwrap();
    let span = owner
        .reserve_recoverable_span(
            limen_server::basis::nest::logical_range(domain),
            reserve,
            window,
            Rights::READ_WRITE,
            Fast,
        )
        .unwrap();
    nest.configure_fault_route(span, reserve, push, Fast)
        .unwrap();
    assert_ne!(previous, span);
    assert_eq!(fault_delivery::deliver(), Err(fault::Error::Gone));
    assert!(queue.claim(pull, Fast).unwrap().is_none());
    smp::fault_work(Step::End(Some(
        limen_server::basis::unit::FaultReason::SourceShut,
    )));
    let qualification = owner.qualification().id();
    let primary_deck = owner.deck();
    let select = |deck, receiver| {
        let physical = if deck == primary_deck {
            grants.primary
        } else {
            assert_eq!(deck, peer.0);
            grants.peer
        };
        fill.flat
            .select_recoverable_shared(
                held,
                publication,
                &fill.select,
                physical,
                fill.bytes,
                material::grip::Spec::for_admitted(deck, qualification, Rights::READ_WRITE),
                receiver,
                Fast,
            )
            .unwrap()
    };
    let access = select(owner.deck(), &PRIMARY);
    let terms = RecoveryAddress {
        deck: owner.deck(),
        span,
        address: limen_server::basis::nest::logical_address(InternalAddress::new(address + 8)),
        access: Rights::READ,
    };
    let arm = |subject, expected, permit| {
        smp::wait_work(WaitStep::Arm(Arm {
            execution: peer,
            permit,
            subject,
            expected,
        }));
        smp::wait_work(WaitStep::Quiet);
    };
    let finish = || {
        smp::wait_work(WaitStep::Select);
        smp::wait_work(WaitStep::Finish);
    };
    let original = nest.request_recovery(terms, pager, Fast).unwrap();
    arm(
        NestCondition::Recovery(original),
        WaitOutcome::Event,
        observer,
    );
    let mapped_view = unsafe {
        owner.publish_recovery(
            original,
            RecoveryInput {
                held,
                publication,
                access,
            },
            &PRIMARY,
            pager,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        nest.observe_view(mapped_view).unwrap().phase(),
        mapping::ViewPhase::Installing
    );
    let decision = nest.recovery_decision(original).unwrap();
    assert!(
        matches!(decision, RecoveryDecision::Published { view: projected_view, revision: 1, .. } if projected_view == mapped_view)
    );
    assert_eq!(
        nest.acknowledge_recovery(original, decision),
        Err(mapping::Error::Busy)
    );
    finish();
    arm(
        NestCondition::Accessible(mapped_view, 1),
        WaitOutcome::Event,
        observer,
    );
    assert_eq!(
        unsafe { owner.advance_view(mapped_view, Fast) },
        Ok(ViewProgress::Active)
    );
    finish();

    let narrowed = owner
        .begin_protect(mapped_view, 1, Rights::READ, None, Fast)
        .unwrap();
    arm(
        NestCondition::Accessible(mapped_view, narrowed),
        WaitOutcome::Event,
        observer,
    );
    finish_protection(owner, mapped_view, narrowed);
    finish();

    let access = select(owner.deck(), &WIDEN);
    let widened = owner
        .begin_protect(
            mapped_view,
            narrowed,
            Rights::READ_WRITE,
            Some((&WIDEN, access)),
            Fast,
        )
        .unwrap();
    arm(
        NestCondition::Accessible(mapped_view, narrowed),
        WaitOutcome::SourceShut,
        observer,
    );
    finish_protection(owner, mapped_view, widened);
    finish();
    // The waiter saw SourceShut for the old revision. Its observation
    // leaves the replacement active on the same Memo.
    assert_eq!(nest.memo_view_counts(mapped_view.memo()), Ok((1, 1)));
    let current = nest.observe_view(mapped_view).unwrap();
    assert_eq!(current.phase(), mapping::ViewPhase::Active);
    assert_eq!(current.revision(), widened);
    assert_eq!(current.access(), access);

    let previous = nest.request_recovery(terms, pager, Fast).unwrap();
    arm(
        NestCondition::Recovery(previous),
        WaitOutcome::SourceShut,
        observer,
    );
    let retry = nest.retry_recovery(previous, Fast).unwrap();
    assert_eq!(nest.recovery_decision(retry), Ok(RecoveryDecision::Waiting));
    finish();

    let (inspect, revoke) = nest
        .locate(owner.id())
        .derive_deck(
            observer,
            deck_supply,
            &INSPECT,
            DeckRights::only(DeckOperation::Inspect),
            Fast,
        )
        .unwrap();
    arm(
        NestCondition::Recovery(retry),
        WaitOutcome::Cancelled,
        inspect,
    );
    revoke.revoke().unwrap();
    finish();
    assert_eq!(nest.recovery_decision(retry), Ok(RecoveryDecision::Waiting));
    inspect.release().unwrap();
    deck_child(deck_supply, revoke.pend_id())
        .reclaim(Fast)
        .unwrap();

    arm(NestCondition::Recovery(retry), WaitOutcome::Event, observer);
    let decision = nest.cancel_recovery(retry, Fast).unwrap();
    assert_eq!(decision, RecoveryDecision::Cancelled);
    assert_eq!(
        nest.acknowledge_recovery(retry, decision),
        Err(mapping::Error::Busy)
    );
    finish();
    nest.acknowledge_recovery(retry, decision).unwrap();
    write("PASS sign-nest publishing=1 installing=1 protecting=2 retry=1 revoke=1 receipt=1\n");
    let route = Route {
        qualification: owner.qualification().id(),
        nest,
        queue,
        pull,
        deck: peer.0,
        permit: peer.1,
        span,
        address,
    };
    check_cancelled_wait(route);
    assert_material_busy(fill);
    let project = owner
        .nest()
        .prepare_project(mapped_view.memo(), peer.0, peer.1, Rights::READ_WRITE)
        .unwrap();
    let second = internal_view::project_from(project, select(peer.0, &PEER), &PEER).unwrap();
    internal_view::advance(second, ViewProgress::Active);
    smp::fault_work(Step::StartWriter(
        nest,
        peer.0,
        peer.1,
        span,
        address + 8,
        UPDATED_WORD,
        CLIENT_TAIL,
    ));
    assert_eq!(
        unsafe { ((address + 8) as *const u64).read_volatile() },
        UPDATED_WORD
    );
    assert_eq!(
        unsafe { ((address + PAGE - 8) as *const u64).read_volatile() },
        CLIENT_TAIL
    );
    (
        Eviction {
            route,
            close,
            publication: queue_publication,
            supplies: delivery_supplies,
            push,
            second,
            original,
        },
        NativeView {
            span,
            mapped_view,
            access,
        },
    )
}

fn finish_protection(owner: &mut Custody<'_, '_>, projected_view: ViewId, revision: u64) {
    for _ in 0..6 {
        match unsafe { owner.advance_view(projected_view, Fast) }.unwrap() {
            ViewProgress::Active => {
                assert_eq!(
                    owner
                        .nest()
                        .observe_view(projected_view)
                        .unwrap()
                        .revision(),
                    revision,
                );
                return;
            }
            ViewProgress::Pending => {}
            ViewProgress::Removed => panic!("the original projection was removed"),
        }
    }
    panic!("the original projection protection did not settle");
}
#[inline(never)]
fn check_cancelled_wait(route: Route) {
    smp::fault_work(Step::Start(
        route.nest,
        route.deck,
        route.permit,
        route.span,
        route.address + 8,
    ));
    let attempt = fault_delivery::deliver().unwrap();
    smp::fault_work(Step::Park);
    smp::fault_work(Step::Cancel);
    let (claim, notice) = route.queue.claim(route.pull, Fast).unwrap().unwrap();
    assert_eq!(notice.attempt(), attempt);
    assert_eq!(route.queue.receive(claim), Ok(notice));
    route
        .nest
        .acknowledge_recovery(attempt, RecoveryDecision::Cancelled)
        .unwrap();
}

#[inline(never)]
fn assert_material_busy(fill: &recovery_fill::Fill<'_>) {
    let original = fill.flat.inspect(fill.page).unwrap().unwrap();
    let request = Request::new(
        ByteLength::new(PAGE),
        Alignment::new(PAGE).unwrap(),
        fill.candidate_ram,
        None,
        RamPurpose::Cell,
    )
    .unwrap();
    let mut observed = [LookupObservation::EMPTY; 1];
    let mut search = fill
        .allowance
        .source()
        .lookup(request, None, &mut observed)
        .unwrap();
    loop {
        match search.step().unwrap() {
            Search::NoRange => break,
            Search::Pending => (),
            Search::Candidate(_) => panic!("original resident allocation is still owned"),
        }
    }
    assert_eq!(
        fill.flat.inspect(fill.page).unwrap().unwrap().held,
        original.held
    );
}

impl Eviction {
    pub(super) fn retire_peer(&self, owner: &mut Custody<'_, '_>) {
        owner.nest().unproject(self.second, 1).unwrap();
        internal_view::advance(self.second, ViewProgress::Removed);
    }
}

static ROUTE: TurnLock<Option<Route>> = TurnLock::new(None);
static OUTPUT: TurnLock<Option<(RecoveryAttempt, ViewId, recovery_fill::Restored)>> =
    TurnLock::new(None);
// One synchronously lent, immutable offer. The major retains this value and
// every reference in it until the peer has returned and reaped the Pager.
static OFFER: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());

fn run(current: &mut Current) -> u64 {
    let route = ROUTE.acquire(|r| r.unwrap()).unwrap();
    let attempt = claim(current, route);
    let offer = OFFER.swap(ptr::null_mut(), Ordering::Acquire);
    assert!(!offer.is_null());
    let fill = unsafe { &*offer.cast::<recovery_fill::Fill<'_>>() };
    let page = unsafe { fill.restore(1) };
    let mapped_view = publish(route, attempt, fill, &page);
    OUTPUT
        .acquire(|s| assert!(s.replace((attempt, mapped_view, page)).is_none()))
        .unwrap();
    1
}

#[inline(never)]
fn claim(current: &Current, route: Route) -> RecoveryAttempt {
    let (claim, notice) = route
        .queue
        .claim(route.pull, Fast)
        .unwrap()
        .expect("original fault");
    let incoming = route.queue.receive(claim).unwrap();
    assert_eq!(incoming, notice);
    assert_ne!(notice.occupancy.unit(), current.occupancy().unwrap().unit());
    assert_eq!(
        notice.target(),
        RecoveryAddress {
            deck: route.deck,
            span: route.span,
            address: limen_server::basis::nest::logical_address(InternalAddress::new(
                route.address + 8
            )),
            access: Rights::READ
        }
    );
    assert_eq!(
        route.nest.recovery_decision(notice.attempt()),
        Ok(RecoveryDecision::Waiting)
    );
    notice.attempt()
}

#[inline(never)]
fn publish(
    route: Route,
    attempt: RecoveryAttempt,
    fill: &recovery_fill::Fill<'_>,
    page: &recovery_fill::Restored,
) -> ViewId {
    let access = fill
        .flat
        .select_recoverable_shared(
            page.held,
            page.publication,
            &fill.select,
            page.grants.peer,
            fill.bytes,
            material::grip::Spec::for_admitted(route.deck, route.qualification, Rights::READ),
            &RESTORED,
            Fast,
        )
        .unwrap();
    let input = RecoveryInput {
        held: page.held,
        publication: page.publication,
        access,
    };
    let slot = smp::resident_deck();
    let mapped_view =
        unsafe { slot.publish_recovery(route.deck, attempt, input, &RESTORED, route.permit, Fast) }
            .unwrap();
    assert_eq!(
        unsafe { slot.publish_recovery(route.deck, attempt, input, &RESTORED, route.permit, Fast) },
        Ok(mapped_view)
    );
    mapped_view
}

fn claim_and_exit(current: &mut Current) -> u64 {
    let route = ROUTE.acquire(|r| r.unwrap()).unwrap();
    let (_, n) = route.queue.claim(route.pull, Fast).unwrap().unwrap();
    assert_ne!(current.occupancy().unwrap().unit(), n.occupancy.unit());
    0
}
pub(crate) fn schedule(exec: &'static Resident, abandon: bool) {
    let route = ROUTE.acquire(|r| r.unwrap()).unwrap();
    let pager = unsafe {
        limen_server::cross::founding::create_with_deck_permit(
            &exec.units,
            if abandon { claim_and_exit } else { run },
            smp::resident_deck().execution_binding(route.deck).unwrap(),
            route.permit,
            None,
        )
    }
    .unwrap();
    admission::submit(&exec.units, &exec.room, pager).unwrap();
    let leave = occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
        .unwrap()
        .unwrap();
    assert_eq!(leave.unit(), pager);
    occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, leave).unwrap();
    ending::finish_end(&exec.units, &exec.room, pager).unwrap();
    assert_eq!(
        exec.units.reap(pager),
        Ok(limen_server::basis::unit::End::Returned {
            value: if abandon { 0 } else { 1 }
        })
    );
}
pub(super) fn restore(
    evicted: Eviction,
    owner: &mut Custody<'_, '_>,
    fill: &recovery_fill::Fill<'_>,
) -> recovery_fill::Restored {
    fn share<T: Sync>(input: &T) -> *mut () {
        ptr::from_ref(input).cast_mut().cast()
    }
    let r = evicted.route;
    assert_eq!(fill.flat.inspect(fill.page), Ok(None));
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(
                InternalAddress::new(r.address)
            )),
        Ok(None)
    );
    let old = r.nest.recovery_decision(evicted.original).unwrap();
    r.nest.acknowledge_recovery(evicted.original, old).unwrap();
    smp::fault_work(Step::Refault);
    let request = fault_delivery::deliver().unwrap();
    smp::fault_work(Step::Park);
    ROUTE.acquire(|s| assert!(s.replace(r).is_none())).unwrap();
    assert!(OFFER.swap(share(fill), Ordering::Release).is_null());
    smp::run_pager(true);
    let claimed = evicted
        .close
        .claim_at(0)
        .unwrap()
        .expect("departed Pager's claim");
    r.queue.release_claim(claimed).unwrap();
    assert_eq!(r.queue.receive(claimed), Err(delivery::Error::Gone));
    assert_eq!(
        r.nest.recovery_decision(request),
        Ok(RecoveryDecision::Waiting)
    );
    smp::run_pager(false);
    ROUTE.acquire(|r| r.take().unwrap()).unwrap();
    let (attempt, mapped_view, page) = OUTPUT.acquire(|r| r.take().unwrap()).unwrap();
    assert_eq!(attempt, request);
    assert!(!r.nest.recovery_ready(attempt, Fast).unwrap());
    internal_view::advance(mapped_view, ViewProgress::Active);
    smp::fault_work(Step::Wake(true));
    smp::fault_work(Step::Resume(Some(UPDATED_WORD)));
    let decision = r.nest.recovery_decision(attempt).unwrap();
    owner
        .nest()
        .retract_recovery(attempt, mapped_view.memo())
        .unwrap();
    internal_view::advance(mapped_view, ViewProgress::Removed);
    let RecoveryDecision::Published { input, .. } = decision else {
        panic!("accepted restore");
    };
    assert_eq!(
        internal_view::publish(r.deck, attempt, input, &RESTORED, r.permit),
        Ok(mapped_view)
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(
                InternalAddress::new(r.address)
            )),
        Ok(None)
    );
    r.nest.acknowledge_recovery(attempt, decision).unwrap();
    assert_eq!(
        internal_view::publish(r.deck, attempt, input, &RESTORED, r.permit),
        Err(mapping::Error::Gone)
    );
    evicted.close.shut().unwrap();
    evicted.close.close_route_at(0, Fast).unwrap();
    assert_eq!(evicted.close.drain_at(0), Ok(None));
    owner.nest().begin_release_span(r.span).unwrap();
    owner.finish_release_span(r.span).unwrap();
    evicted.push.release().unwrap();
    r.pull.release().unwrap();
    limen_server::verification::retire_delivery(
        evicted.publication,
        &QUEUE_OBJECT,
        evicted.supplies,
        &[evicted.push.pend_id()],
        r.pull.pend_id(),
    );
    write(
        "PASS ram-pager original-writer=1 two-retirements=1 independent-receive=1 candidate-fill=1 restore=1 original-instruction=1 sentinel=1 replay=1 claim-takeover=1 cancelled-wait=1 source-closed=1 material-busy=1 failed-save-fill=1\n",
    );
    page
}

fn deck_child(
    supply: &'static PendPool<DeckPermit>,
    original: pend::PendId,
) -> pend::PooledRecord<DeckPermit> {
    let mut cursor = pend::RecordCursor::default();
    for _ in 0..64 {
        match supply.discover_child(&mut cursor, 64).unwrap() {
            pend::RecordDiscovery::Found(record) if record.pend_id() == original => return record,
            pend::RecordDiscovery::Found(_) | pend::RecordDiscovery::More => {}
            pend::RecordDiscovery::End => break,
        }
    }
    panic!("the exact Context child remains in its original pool")
}
