//! Native verification of the shared descriptor, route and delivered retry logic.
//!
//! The image supplies a real installed custody and its original Flat-backed
//! recovery reservation. The notice carries a normally issued logical Unit / Room
//! occupancy retained in this fixture; it is not a machine fault report. No native
//! trap, departure receipt or resumable frame is manufactured by these checks.

use core::{
    mem::MaybeUninit,
    sync::atomic::{AtomicBool, Ordering},
};

use metal::model::InternalAddress;
use {
    crate::{
        basis::{
            cage::{CageStorage, ObjectProgress, ObjectSlot},
            hold::RecoveryWindow,
            mapping::{
                self, DeckPermit, FaultNotice, NestReserve, NestStorage, RecoveryAddress,
                RecoveryDecision, RevocationProgress, delivery,
            },
            pend::{
                self, HoldingAccess, HoldingSlot, PendId, PendPool, RecordCursor, RecordDiscovery,
                RootSupply,
            },
            room::{Admissions, Occupancy, Participants, Processors, Room},
            unit::{self, KernelProfile, Lifecycle, Stacks, UnitRecord, Units},
        },
        cross::custody::internal::{Binding, Custody},
        utils::sync::treaty::{TurnMode::Fast, TurnWorkspace},
    },
    metal::{
        memory::mmu::treaty::Privilege,
        processor::treaty::{DispatchSet, Dispatchers, PageFaultCause, ProcessorId},
    },
};

// The logical notice uses the original source, reservation, Context and
// delivery grants. Unlike the native dispatcher it has no Unit/fault Turn.
const TURNS: usize = 7 + RecoveryWindow::TURNS + 3 * pend::CHAIN_TURNS;
const PINS: usize = RecoveryWindow::PINS + 3 * pend::HOLDING_PINS;
const DEADLINE: u64 = 0x1122_3344_5566_7788;

struct DescriptionSample {
    units: unit::KernelPool<()>,
    room: Room,
    _dispatchers: DispatchSet<Occupancy>,
}

extern "C" fn never_entered(_: *const ()) -> ! {
    panic!("the logical notice sample has no machine entry");
}

fn description_sample(processor: ProcessorId) -> (&'static DescriptionSample, Occupancy) {
    static ONCE: AtomicBool = AtomicBool::new(false);
    static mut STACKS: Stacks = {
        use metal::processor::treaty::{Stack, stack};
        static mut STORAGE: [Stack<{ stack::UNIT }>; 2] = [const { Stack::new() }; 2];
        Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
    };
    static mut RECORDS: [UnitRecord<()>; 1] = [UnitRecord::EMPTY];
    static mut ADMISSIONS: Admissions<1> = Admissions::new();
    static mut PARTICIPANTS: Participants<1> = Participants::new();
    static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
        use metal::processor::treaty::{Stack, stack};
        static mut STORAGE: [Stack<{ stack::DISPATCHER }>; 1] = [const { Stack::new() }; 1];
        Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
    };
    static mut SAMPLE: MaybeUninit<DescriptionSample> = MaybeUninit::uninit();
    assert!(!ONCE.swap(true, Ordering::Relaxed));
    // This one test owns the prepaid resident records for the image lifetime.
    let sample = unsafe {
        let units = unit::Pool::new(
            Units::new(
                &mut *(&raw mut STACKS),
                &mut *(&raw mut RECORDS),
                never_entered,
            ),
            KernelProfile::Direct,
        );
        let dispatchers = (&mut *(&raw mut DISPATCHERS)).bind();
        let room = Room::new(
            units.scope,
            dispatchers.identity(),
            2,
            &mut *(&raw mut ADMISSIONS),
            &mut *(&raw mut PARTICIPANTS),
        );
        (&mut *(&raw mut SAMPLE)).write(DescriptionSample {
            units,
            room,
            _dispatchers: dispatchers,
        })
    };
    let mut space = TurnWorkspace::<2>::new();
    let mut plan = space.plan();
    plan.insert(&sample.units.state).unwrap();
    plan.insert(&sample.room.state).unwrap();
    let occupancy = plan
        .acquire(Fast, |held| {
            let (units, room) = held
                .access_pair(&sample.units.state, &sample.room.state)
                .unwrap();
            let unit = units.vacant().unwrap();
            units.publish(unit, (), unit::Origin::default()).unwrap();
            room.attach(processor).unwrap();
            room.submit_description(unit, Processors::Qualified(processor, None))
                .unwrap();
            let candidate = room.nominate(processor).unwrap().unwrap();
            assert_eq!(candidate.unit(), unit);
            room.occupy_candidate(candidate, false).unwrap()
        })
        .unwrap();
    (sample, occupancy)
}

fn publish(
    binding: Binding,
    terms: RecoveryAddress,
    permit: HoldingAccess<DeckPermit>,
    occupancy: Occupancy,
) -> Result<FaultNotice, mapping::Error> {
    let target = binding.deck().fault_target(
        terms.address,
        terms.access,
        binding.qualification(),
        Privilege::Kernel,
        |_| Ok(()),
    )?;
    let admission = target.prepare(permit)?;
    submit(binding, &admission, occupancy)
}

fn submit(
    binding: Binding,
    admission: &mapping::recovery::fault::FaultAdmission<'_>,
    occupancy: Occupancy,
) -> Result<FaultNotice, mapping::Error> {
    let mut space = TurnWorkspace::<TURNS>::new();
    let mut pins = [const { None }; PINS];
    let mut plan = space.plan_with_pins(&mut pins);
    binding.plan(&mut plan)?;
    admission.plan(&mut plan)?;
    plan.acquire(Fast, |held| {
        binding.check_execution(held)?;
        admission.publish(
            held,
            occupancy,
            InternalAddress::new(never_entered as *const () as usize as u64),
            PageFaultCause::Load,
            DEADLINE,
        )
    })?
}

fn retry(binding: Binding, original: &FaultNotice) -> Result<FaultNotice, mapping::Error> {
    let retry = binding.deck().owner().prepare_fault_retry(original)?;
    let mut space = TurnWorkspace::<TURNS>::new();
    let mut pins = [const { None }; PINS];
    let mut plan = space.plan_with_pins(&mut pins);
    binding.plan(&mut plan)?;
    retry.plan(&mut plan)?;
    plan.acquire(Fast, |held| {
        binding.check_continuation(held)?;
        retry.publish(held)
    })?
}

fn requests(nest: &NestStorage, deck: mapping::DeckId) -> [Option<mapping::RecoveryAttempt>; 3] {
    core::array::from_fn(|i| {
        nest.locate(deck.nest())
            .recovery_request_at(i)
            .unwrap()
            .map(|(attempt, _, _)| attempt)
    })
}

/// Exercise production logical delivery with the image's original installed
/// provider and live recovery reservation. The caller has not published a
/// View or recovery request in this fixture yet.
#[inline(never)]
pub fn check_delivery(
    custody: &Custody<'_, '_>,
    terms: RecoveryAddress,
    permit: HoldingAccess<DeckPermit>,
    reserve: HoldingAccess<NestReserve>,
    supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
) {
    static mut STORAGE: delivery::Storage<1, 1> = delivery::Storage::new();
    static mut QUEUE: MaybeUninit<delivery::Queue> = MaybeUninit::uninit();
    static PUSH: HoldingSlot<delivery::Push> = HoldingSlot::new();
    static NEXT_PUSH: HoldingSlot<delivery::Push> = HoldingSlot::new();
    static PULL: HoldingSlot<delivery::Pull> = HoldingSlot::new();
    let binding = custody.execution_binding();
    assert_eq!(binding.deck(), terms.deck);
    let nest = custody.nest();
    let (sample, occupancy) =
        description_sample(metal::processor::treaty::try_current_processor().unwrap());
    let (queue, owner, close) = unsafe {
        (&mut *(&raw mut QUEUE)).write(delivery::Queue::new(&mut *(&raw mut STORAGE)).unwrap())
    }
    .split();
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<delivery::Owner> = ObjectSlot::new();
    let home = HOME.create().unwrap();
    let publication = owner
        .publish_in(home.directory(), &OBJECT, Fast)
        .ok()
        .unwrap();
    let (push, revoker) = publication
        .issue_push(RootSupply::new(supplies.0, &PUSH), Fast)
        .unwrap();
    let (pull, _) = publication
        .issue_pull(RootSupply::new(supplies.1, &PULL), Fast)
        .unwrap();
    assert_eq!(requests(nest, terms.deck), [None; 3]);
    assert_eq!(
        publish(binding, terms, permit, occupancy),
        Err(mapping::Error::Shut)
    );
    assert_eq!(requests(nest, terms.deck), [None; 3]);
    nest.configure_fault_route(terms.span, reserve, push, Fast)
        .unwrap();

    // Native inspection is outside the logical Turn. The logical owner
    // must still refuse a different audience before issuing any request.
    for (privilege, native_denied, expected) in [
        (Privilege::Kernel, true, mapping::Error::Busy),
        (Privilege::User, false, mapping::Error::Scope),
    ] {
        let mut inspected = false;
        let result = binding.deck().fault_target(
            terms.address,
            terms.access,
            binding.qualification(),
            privilege,
            |range| {
                assert!(range.contains(terms.address));
                assert_eq!(requests(nest, terms.deck), [None; 3]);
                inspected = true;
                if native_denied {
                    Err(mapping::Error::Busy)
                } else {
                    Ok(())
                }
            },
        );
        assert!(inspected);
        assert!(matches!(result, Err(error) if error == expected));
        assert_eq!(queue.claim(pull, Fast), Ok(None));
        assert_eq!(requests(nest, terms.deck), [None; 3]);
    }
    // A load cannot silently publish a write request. Both roles are
    // admissible on the source, so the refusal is specific to the report.
    let write = RecoveryAddress {
        access: crate::basis::material::Rights::WRITE,
        ..terms
    };
    assert_eq!(
        publish(binding, write, permit, occupancy),
        Err(mapping::Error::Scope)
    );
    assert_eq!(queue.claim(pull, Fast), Ok(None));
    assert_eq!(requests(nest, terms.deck), [None; 3]);
    let first = publish(binding, terms, permit, occupancy).unwrap();
    assert_eq!(first.target(), terms);
    let original_requests = requests(nest, terms.deck);
    assert_eq!(original_requests.iter().flatten().count(), 1);
    assert_eq!(
        publish(binding, terms, permit, occupancy),
        Err(mapping::Error::Delivery(delivery::Error::Capacity))
    );
    assert_eq!(
        retry(binding, &first),
        Err(mapping::Error::Delivery(delivery::Error::Capacity))
    );
    assert_eq!(requests(nest, terms.deck), original_requests);
    assert_eq!(
        nest.recovery_decision(first.attempt()),
        Ok(RecoveryDecision::Waiting)
    );
    assert_eq!(
        nest.retry_recovery(first.attempt(), Fast),
        Err(mapping::Error::Scope)
    );
    assert_eq!(requests(nest, terms.deck), original_requests);
    assert_eq!(
        nest.recovery_decision(first.attempt()),
        Ok(RecoveryDecision::Waiting)
    );

    let (claim, notice) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(notice, first);
    assert_eq!(queue.claim(pull, Fast), Err(delivery::Error::Busy));
    let descriptor = queue.descriptor(claim).unwrap();
    assert_eq!(&descriptor[..8], &[1, 13, 0, 0, 0, 0, 0, 0]);
    assert_eq!(
        u64::from_le_bytes(descriptor[16..24].try_into().unwrap()),
        first.pc.get()
    );
    assert_eq!(
        u64::from_le_bytes(descriptor[24..32].try_into().unwrap()),
        terms.address.get()
    );
    assert_eq!(
        u64::from_le_bytes(descriptor[32..].try_into().unwrap()),
        DEADLINE
    );
    for (cause, encoding) in [
        (PageFaultCause::Instruction, 12),
        (PageFaultCause::Load, 13),
        (PageFaultCause::Store, 15),
    ] {
        let mut sample = first;
        sample.cause = cause;
        assert_eq!(sample.descriptor(1)[1], encoding);
        if cause != first.cause {
            assert_eq!(retry(binding, &sample), Err(mapping::Error::Scope));
        }
    }
    assert_eq!(close.claim_at(0), Ok(Some(claim)));
    queue.release_claim(claim).unwrap();
    assert_eq!(close.claim_at(0), Ok(None));
    assert_eq!(queue.descriptor(claim), Err(delivery::Error::Gone));
    let (takeover, same) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_ne!(takeover, claim);
    assert_eq!(same, first);
    assert_eq!(queue.descriptor(takeover), Ok(descriptor));
    assert_eq!(queue.receive(claim), Err(delivery::Error::Gone));
    assert_eq!(queue.release_claim(claim), Err(delivery::Error::Gone));
    assert_eq!(close.claim_at(0), Ok(Some(takeover)));
    assert_eq!(queue.receive(takeover), Ok(first));

    let next = retry(binding, &first).unwrap();
    assert_eq!(next.attempt().request, first.attempt().request);
    assert_ne!(next.attempt(), first.attempt());
    assert_eq!(next.target(), first.target());
    assert_eq!(next.occupancy, first.occupancy);
    assert_eq!(next.descriptor(1), first.descriptor(1));
    assert_eq!(
        nest.recovery_decision(first.attempt()),
        Err(mapping::Error::Gone)
    );
    assert_eq!(retry(binding, &first), Err(mapping::Error::Gone));
    let (retained_claim, updated) = queue.claim(pull, Fast).unwrap().unwrap();
    assert_eq!(updated, next);

    let stale_retry = nest.prepare_fault_retry(&next).unwrap();
    let stale_route = binding
        .deck()
        .fault_target(
            terms.address,
            terms.access,
            binding.qualification(),
            Privilege::Kernel,
            |_| Ok(()),
        )
        .unwrap();
    let stale_admission = stale_route.prepare(permit).unwrap();
    let sweep = revoker.revoke().unwrap();
    let mut detached = false;
    for _ in 0..8 {
        nest.locate(terms.deck.nest())
            .advance_revoke(&sweep, Fast)
            .unwrap();
        match nest.settle_fault_route(terms.span, Fast) {
            Ok(()) => {
                detached = true;
                break;
            }
            Err(mapping::Error::Busy) => (),
            result => panic!("original route discovery: {result:?}"),
        }
    }
    assert!(detached);
    assert_eq!(
        nest.settle_fault_route(terms.span, Fast),
        Err(mapping::Error::Gone)
    );
    assert_eq!(retry(binding, &next), Err(mapping::Error::Shut));
    assert_eq!(
        nest.recovery_decision(next.attempt()),
        Ok(RecoveryDecision::Waiting)
    );
    let mut settled = false;
    for _ in 0..8 {
        if nest
            .locate(terms.deck.nest())
            .advance_revoke(&sweep, Fast)
            .unwrap()
            == RevocationProgress::Settled
        {
            settled = true;
            break;
        }
    }
    assert!(settled);

    let (next_push, _) = publication
        .issue_push(RootSupply::new(supplies.0, &NEXT_PUSH), Fast)
        .unwrap();
    nest.configure_fault_route(terms.span, reserve, next_push, Fast)
        .unwrap();
    assert_eq!(
        nest.settle_fault_route(terms.span, Fast),
        Err(mapping::Error::Busy)
    );
    let retained_requests = requests(nest, terms.deck);
    assert_eq!(
        submit(binding, &stale_admission, occupancy),
        Err(mapping::Error::Shut)
    );
    assert_eq!(requests(nest, terms.deck), retained_requests);
    let mut space = TurnWorkspace::<TURNS>::new();
    let mut pins = [const { None }; PINS];
    let mut plan = space.plan_with_pins(&mut pins);
    binding.plan(&mut plan).unwrap();
    stale_retry.plan(&mut plan).unwrap();
    assert_eq!(
        plan.acquire(Fast, |held| stale_retry.publish(held))
            .unwrap(),
        Err(mapping::Error::Shut)
    );
    assert_eq!(
        nest.recovery_decision(next.attempt()),
        Ok(RecoveryDecision::Waiting)
    );
    assert_eq!(close.claim_at(0), Ok(Some(retained_claim)));
    assert_eq!(close.close_route_at(0, Fast), Err(mapping::Error::Busy));

    close.shut().unwrap();
    assert_eq!(queue.claim(pull, Fast), Err(delivery::Error::Shut));
    assert_eq!(
        retry(binding, &next),
        Err(mapping::Error::Delivery(delivery::Error::Shut))
    );
    let observed = queue.0.acquire(|state| state.routes[0]).unwrap();
    assert_eq!(observed, Some(terms.span));
    // The queue owner independently settles the replacement route while an
    // original claim is still retained. Neither action consumes the request.
    close.close_route_at(0, Fast).unwrap();
    close.close_route_at(0, Fast).unwrap();
    assert_eq!(
        nest.settle_fault_route(terms.span, Fast),
        Err(mapping::Error::Gone)
    );
    assert_eq!(queue.receive(retained_claim), Ok(next));
    assert_eq!(close.claim_at(0), Ok(None));
    assert_eq!(queue.receive(retained_claim), Err(delivery::Error::Gone));
    assert_eq!(close.drain_at(0), Ok(None));
    assert_eq!(
        nest.cancel_recovery(next.attempt(), Fast),
        Ok(RecoveryDecision::Cancelled)
    );
    nest.acknowledge_recovery(next.attempt(), RecoveryDecision::Cancelled)
        .unwrap();
    assert_eq!(requests(nest, terms.deck), [None; 3]);
    push.release().unwrap();
    next_push.release().unwrap();
    pull.release().unwrap();
    retire_delivery(
        publication,
        &OBJECT,
        supplies,
        &[push.pend_id(), next_push.pend_id()],
        pull.pend_id(),
    );

    check_fifo(
        binding,
        terms,
        permit,
        reserve,
        occupancy,
        supplies,
        (claim, queue, observed.unwrap()),
    );
    metal::boot::treaty::write(
        "PASS fault-queue wrap=1 request-reuse=1 original-descriptor=1 last-claim=1 shutdown-drain=1\n",
    );

    // Keep the description's original logical identity. This fixture never
    // entered hardware and therefore does not invent a machine Leave to refund it.
    assert_eq!(
        sample.units.lifecycle(occupancy.unit()),
        Ok(Lifecycle::Living)
    );
    sample
        .room
        .state
        .acquire(|room| room.check_occupied(occupancy))
        .unwrap()
        .unwrap();
    metal::boot::treaty::write(
        "PASS logical-fault-delivery queue=1 full-atomic=1 delivered-retry=1 stale-attempt=1 claim-takeover=1 revoked-route=1 stale-route=1 closed-claim=1 independent-cleanup=1 native-capture=0\n",
    );
}

/// Exercise several deliveries for one request. Its old attempts remain
/// ordered messages even after a retry and reuse of the first physical slot.
#[inline(never)]
fn check_fifo(
    binding: Binding,
    terms: RecoveryAddress,
    permit: HoldingAccess<DeckPermit>,
    reserve: HoldingAccess<NestReserve>,
    occupancy: Occupancy,
    supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    foreign: (delivery::Claim, &'static delivery::Queue, mapping::SpanId),
) {
    static mut STORAGE: [delivery::Storage<3, 1>; 2] = [const { delivery::Storage::new() }; 2];
    static mut QUEUES: [MaybeUninit<delivery::Queue>; 2] = [const { MaybeUninit::uninit() }; 2];
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: ObjectSlot<delivery::Owner> = ObjectSlot::new();
    static PUSH: HoldingSlot<delivery::Push> = HoldingSlot::new();
    static PULL: HoldingSlot<delivery::Pull> = HoldingSlot::new();
    let nest = binding.deck().owner();
    let home = HOME.create().unwrap();
    // The enclosing single-use fixture owns both arrays. Each pair is
    // installed once. Only the original Cage and settled supplies recur.
    let (queues, supplies_array) = unsafe { (&mut *(&raw mut QUEUES), &mut *(&raw mut STORAGE)) };
    for (index, (position, storage)) in queues.iter_mut().zip(supplies_array).enumerate() {
        let last = index == 1;
        let queue = position.write(delivery::Queue::new(storage).unwrap());
        if last {
            // Seed only the private generation. All real claims, release,
            // exhaustion and drain go through the original owner paths.
            queue.0.get_mut().claim.generation = core::num::NonZeroU64::new(u64::MAX - 3);
        }
        let (queue, owner, close) = queue.split();
        let publication = owner
            .publish_in(home.directory(), &OBJECT, Fast)
            .ok()
            .unwrap();
        let (push, _) = publication
            .issue_push(RootSupply::new(supplies.0, &PUSH), Fast)
            .unwrap();
        let (pull, _) = publication
            .issue_pull(RootSupply::new(supplies.1, &PULL), Fast)
            .unwrap();
        nest.configure_fault_route(terms.span, reserve, push, Fast)
            .unwrap();
        // The previous closure worker saved the same Span and index
        // before another worker unlinked its route. Its late settlement
        // cannot remove the replacement even after the old root retired.
        assert_eq!(
            nest.settle_delivery_route(foreign.2, foreign.1, 0, Fast),
            Err(mapping::Error::Gone)
        );
        assert_eq!(
            queue.0.acquire(|state| state.routes[0]).unwrap(),
            Some(terms.span)
        );
        let first = publish(binding, terms, permit, occupancy).unwrap();
        let second = retry(binding, &first).unwrap();
        let third = retry(binding, &second).unwrap();
        assert_eq!(
            retry(binding, &third),
            Err(mapping::Error::Delivery(delivery::Error::Capacity))
        );
        let (old, notice) = queue.claim(pull, Fast).unwrap().unwrap();
        assert_eq!(notice, first);
        assert_eq!(queue.receive(foreign.0), Err(delivery::Error::Gone));
        assert_eq!(queue.descriptor(old), Ok(first.descriptor(1)));
        assert_eq!(queue.receive(old), Ok(first));
        let fourth = retry(binding, &third).unwrap();
        let (head, notice) = queue.claim(pull, Fast).unwrap().unwrap();
        assert_eq!(notice, second);
        assert_eq!(close.claim_at(0), Ok(None));
        assert_eq!(close.claim_at(1), Ok(Some(head)));
        assert_eq!(queue.receive(old), Err(delivery::Error::Gone));
        assert_eq!(queue.descriptor(head), Ok(second.descriptor(2)));
        assert_eq!(queue.receive(head), Ok(second));
        let (head, notice) = queue.claim(pull, Fast).unwrap().unwrap();
        assert_eq!(notice, third);
        let fifth = retry(binding, &fourth).unwrap();
        assert_eq!(close.drain_at(0), Err(delivery::Error::Busy));

        // A queued notice, even a claimed one, survives settlement and
        // reuse of the original request position by an undelivered request.
        assert_eq!(
            nest.cancel_recovery(fifth.attempt(), Fast),
            Ok(RecoveryDecision::Cancelled)
        );
        nest.acknowledge_recovery(fifth.attempt(), RecoveryDecision::Cancelled)
            .unwrap();
        let replacement = nest.request_recovery(terms, permit, Fast).unwrap();
        assert_ne!(replacement.request, fifth.attempt().request);
        assert_eq!(requests(nest, terms.deck), [Some(replacement), None, None]);
        assert_eq!(
            nest.recovery_decision(fifth.attempt()),
            Err(mapping::Error::Gone)
        );
        assert_eq!(queue.descriptor(head), Ok(third.descriptor(3)));
        if last {
            assert_eq!(head.generation.get(), u64::MAX);
            assert_eq!(close.claim_at(2), Ok(Some(head)));
            queue.release_claim(head).unwrap();
            assert_eq!(queue.claim(pull, Fast), Err(delivery::Error::Exhausted));
            assert_eq!(queue.descriptor(head), Err(delivery::Error::Gone));
        }

        close.shut().unwrap();
        close.close_route_at(0, Fast).unwrap();
        assert_eq!(close.drain_at(1), Ok(Some(fifth)));
        assert_eq!(close.drain_at(1), Ok(None));
        assert_eq!(close.drain_at(3), Err(delivery::Error::Capacity));
        if last {
            assert_eq!(close.claim_at(2), Ok(None));
        } else {
            assert_eq!(close.claim_at(2), Ok(Some(head)));
            assert_eq!(queue.descriptor(head), Ok(third.descriptor(3)));
        }
        assert_eq!(close.drain_at(2), Ok(Some(third)));
        assert_eq!(queue.receive(head), Err(delivery::Error::Gone));
        assert_eq!(queue.release_claim(head), Err(delivery::Error::Gone));
        assert_eq!(close.drain_at(0), Ok(Some(fourth)));
        assert_eq!(
            nest.recovery_decision(replacement),
            Ok(RecoveryDecision::Waiting)
        );
        assert_eq!(
            nest.cancel_recovery(replacement, Fast),
            Ok(RecoveryDecision::Cancelled)
        );
        nest.acknowledge_recovery(replacement, RecoveryDecision::Cancelled)
            .unwrap();
        push.release().unwrap();
        pull.release().unwrap();
        retire_delivery(
            publication,
            &OBJECT,
            supplies,
            &[push.pend_id()],
            pull.pend_id(),
        );
    }
}

/// Only native fixture callers use this exact original supply settlement.
pub fn retire_delivery(
    publication: delivery::PublishedQueue,
    slot: &'static ObjectSlot<delivery::Owner>,
    supplies: (
        &'static PendPool<delivery::Push>,
        &'static PendPool<delivery::Pull>,
    ),
    push: &[PendId],
    pull: PendId,
) {
    let object = publication.publication();
    object.revoke(Fast).unwrap();
    assert!((0..32).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = slot.returned().unwrap().unwrap();
    returned.take().unwrap().settle().ok().unwrap();
    fn root<P: Copy + Send + Sync>(
        returned: &crate::basis::cage::ReturnedObject<delivery::Owner>,
        supply: &'static PendPool<P>,
        id: PendId,
    ) {
        let mut cursor = RecordCursor::default();
        for _ in 0..64 {
            match returned.discover_root(supply, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(record) if record.pend_id() == id => {
                    record.reclaim(Fast).unwrap();
                    return;
                }
                RecordDiscovery::Found(_) | RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        panic!("original delivery root remains discoverable");
    }
    for id in push {
        root(&returned, supplies.0, *id);
    }
    root(&returned, supplies.1, pull);
    returned.retire(Fast).unwrap();
}
