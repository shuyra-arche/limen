//! Two Users with independent histories, both with and without explicit Forget.
use super::super::{ServiceSupplies, other_deck};
use super::race::{self, Competitor, Order};
use super::script::{Script, image};
use super::{Fast, write};
use core::mem::MaybeUninit;
use limen_server::{basis::copy::QueueObservation, units::request::RouteAccess};
use limen_server::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot, Published},
        copy::{self, Limits, Permit, Queue, QueueOwner, Rights},
        nest::DeckPermit,
        pend::{
            BranchRevoker, HoldingAccess, HoldingSlot, RecordCursor, RecordDiscovery, RootSupply,
            role::{Class, Issuer, Limit, Target},
        },
        unit::{End, UnitId},
    },
    cross::{
        admission,
        continuation::ending,
        custody::internal::Binding,
        founding::create_user_local,
        occupancy::{entry, leave},
    },
    units::{
        delivery::{Domain, Messages, Provider, Roles},
        request::{ReceiptRights, RouteSlot, RouteTarget},
    },
};
use limen_treaty::model::Handle;

#[derive(Clone, Copy)]
enum Message {
    Bytes,
    Payload,
}

#[derive(Clone, Copy)]
enum Scenario {
    Abandon,
    Forget,
    SeparateDeck,
    Snapshot,
    Race(Message, Competitor, Order),
}

impl Scenario {
    fn cross_deck(self) -> bool {
        !matches!(self, Self::Abandon | Self::Forget)
    }
}

fn cases(
    index: usize,
    route: u64,
    receipt: u64,
    id: [u64; 2],
    roles: [u64; 2],
    scenario: Scenario,
) -> u64 {
    let mut script = if scenario.cross_deck() {
        Script::new(index, route, receipt)
    } else {
        Script::local(index, route, receipt)
    };
    if let Scenario::Race(message, competitor, _) = scenario {
        if index == 0 {
            let [receive, branch] = roles;
            let kind = match message {
                Message::Bytes => 3,
                Message::Payload => 4,
            };
            script.call(&[1, 0, receive, branch, kind, 9, 8, 96], &[1]);
            if competitor != Competitor::Exit {
                script.outcome(&[3, 0, receive, 1]);
            }
        } else {
            let [pull, deliver] = roles;
            script.outcome(&[5, 0, pull, deliver, 1]);
        }
        return script.finish();
    }
    if matches!(scenario, Scenario::Snapshot) {
        if index == 0 {
            let [r, b] = roles;
            let request = [1, 0, r, b, 4, 9, 8, 96];
            script.reject(&request, 4);
            script.call(&request, &[1]);
            script.call(&[6, 0, r, 1], &[1, 0]);
            script.call(
                &[6, 0, r, 1],
                &[2, 56, 15, 16, 17, 18, 96, receipt + 1, receipt + 2],
            );
            script.call(&[7, 0, r, 1], &[]);
        } else {
            let [pull, d] = roles;
            let [lo, hi] = id;
            let request = [5, 0, pull, d, 1];
            script.reject(&request, 2);
            script.replay(&request, &[1]);
            script.call(&[6, 0, d, 1, lo, hi, 2], &[2, 8, 1]);
            script.call(&[7, 0, d, 1, lo, hi, 2], &[]);
        }
        return script.finish();
    }
    if matches!(scenario, Scenario::SeparateDeck) && index == 1 {
        let [pull, deliver] = roles;
        // A word belonging to the other caller cannot serve as a local queue grant.
        script.pull(deliver, deliver, [3 << 16, 2, 0]);
        script.pull(pull, deliver, [4 << 16, 1, 0]);
        return script.finish();
    }
    let forget = matches!(scenario, Scenario::Forget);

    if index == 0 {
        let [receive, branch] = roles;
        let reserve = [1, 0, receive, branch, 3, 9, 8, 96];
        let mut body = [0; 19];
        for (i, word) in body[7..].iter_mut().enumerate() {
            *word = 0x0807_0605_0403_0201 + 0x0808_0808_0808_0808 * i as u64;
        }
        body[..7].copy_from_slice(&[2, 136, 15, 16, 17, 18, 96]);
        script.call(&reserve, &[1]);
        script.call(&[6, 0, receive, 1], &body);
        if forget {
            script.call(&[7, 0, receive, 1], &[]);
            script.call(&reserve, &[2]);
            script.call(&[3, 0, receive, 2], &[3]);
            script.call(&[7, 0, receive, 2], &[]);
        } else {
            // A late Cancel on the delivered generation sees the original winner.
            script.call(&[3, 0, receive, 1], &[2]);
        }
    } else {
        let [pull, deliver] = roles;
        let [lo, hi] = id;
        script.call(&[5, 0, pull, deliver, 1], &[1]);
        script.call(&[6, 0, deliver, 1, lo, hi, 1], &[2, 8, 1]);
        if forget {
            script.call(&[7, 0, deliver, 1, lo, hi, 1], &[]);
        }
    }
    script.finish()
}

#[inline(never)]
pub(in super::super) fn check(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
) {
    static mut ROLES: [MaybeUninit<Issuer>; 3] = [const { MaybeUninit::uninit() }; 3];
    const CASES: [Scenario; 4] = [
        Scenario::Abandon,
        Scenario::Forget,
        Scenario::SeparateDeck,
        Scenario::Snapshot,
    ];
    const COUNT: usize = CASES.len() + 2 * race::TRIALS.len();
    static mut SERVICES: [MaybeUninit<Provider<1, 1, 1>>; COUNT] =
        [const { MaybeUninit::uninit() }; COUNT];
    // The peer runs each case once. Reuse the same issuers and resource
    // slots only after the previous generation has returned all of its roots.
    let slots = unsafe { &mut *(&raw mut ROLES) };
    let classes = [Class::RECEIVE, Class::BRANCH, Class::DELIVER];
    let mut slots = slots.iter_mut();
    let roles = classes.map(|class| {
        &*slots
            .next()
            .unwrap()
            .write(Issuer::new(Limit::new(class, 0).unwrap()))
    });
    let services = unsafe { &mut *(&raw mut SERVICES) };
    let races = [Message::Bytes, Message::Payload]
        .into_iter()
        .flat_map(|message| {
            race::TRIALS
                .into_iter()
                .map(move |(other, order)| Scenario::Race(message, other, order))
        });
    for (scenario, service) in CASES.into_iter().chain(races).zip(services) {
        run(exec, binding, permit, supplies, roles, service, scenario);
    }
    write("PASS routed Cage/Copy: two Users, 96-byte Recall, reuse and independent Forget\n");
}

#[inline(never)]
fn run(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
    roles: [&'static Issuer; 3],
    storage: &'static mut MaybeUninit<Provider<1, 1, 1>>,
    scenario: Scenario,
) {
    static USERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static HOME: CageStorage = CageStorage::new();
    static RESOURCES: CageStorage = CageStorage::new();
    static SLOTS: [RouteSlot; 2] = [const { RouteSlot::new() }; 2];
    static QUEUE: Queue<1> = Queue::new();
    static QUEUE_SLOT: ObjectSlot<QueueOwner<1>> = ObjectSlot::new();
    static PUSH: HoldingSlot<Permit> = HoldingSlot::new();
    static PULL: HoldingSlot<Permit> = HoldingSlot::new();

    let forgotten = matches!(scenario, Scenario::Forget | Scenario::Snapshot);
    let cross = scenario.cross_deck();
    let (units, room, dispatchers) = (&exec.units, &exec.room, &exec.dispatchers);
    let [receiver, sender] = USERS.each_ref().map(|s| s.create().unwrap());
    let home = HOME.create().unwrap();
    let resources = RESOURCES.create().unwrap();
    let [r, b, d] = roles;
    let role = |issuer, class, holder: &CageOwner| {
        let (target, handle, revoke) = issue(
            (issuer, Limit::new(class, 0).unwrap()),
            &home,
            holder,
            supplies,
        );
        (target, handle.word(), revoke)
    };
    let (receive, receive_word, _) = role(r, Class::RECEIVE, &receiver);
    let (branch, branch_word, _) = role(b, Class::BRANCH, &receiver);
    let (deliver, deliver_word, revoke) = role(d, Class::DELIVER, &sender);
    let (owner, push, _) = QUEUE
        .create(Limits {
            message_bytes: 96,
            queued_bytes: 96,
        })
        .unwrap()
        .publish_in(
            resources.directory(),
            &QUEUE_SLOT,
            Rights::PUSH.union(Rights::PEEK),
            RootSupply::new(supplies.copies, &PUSH),
            Fast,
        )
        .map_err(|(_, err)| err)
        .unwrap();
    let id = owner.id();
    let (pull, _) = owner
        .issue(
            push,
            Rights::PULL,
            RootSupply::new(supplies.copies, &PULL),
            Fast,
        )
        .unwrap();
    let target = sender.reserve().unwrap();
    let handle = QUEUE
        .share_permit_to_cage(pull, &sender, target, Fast)
        .unwrap();
    sender.receipts().forget(target).unwrap();
    let pull_word = sender.expose_handle(handle).unwrap().word();
    let segments = supplies.segments.capacity().unwrap().free;
    let mut payload = if matches!(
        scenario,
        Scenario::Snapshot | Scenario::Race(Message::Payload, ..)
    ) {
        Some(super::payload::publish(&QUEUE, id, push))
    } else {
        if matches!(scenario, Scenario::SeparateDeck) {
            assert_eq!(deliver_word, receive_word);
        }
        let message: [u8; 96] = core::array::from_fn(|i| (i + 1) as u8);
        let reservation = QUEUE.reserve(id, push, 96, Fast).unwrap();
        QUEUE.publish(reservation, push, &message, Fast).unwrap();
        None
    };
    let head = QUEUE.peek(id, push, Fast).unwrap();
    assert!(matches!(head, QueueObservation::Ready { length: 96, .. }));
    let provider = Provider::new(
        units,
        &receiver,
        Roles {
            receive,
            branch,
            deliver,
        },
        None,
        Some(Messages {
            identity: [9, 8],
            queue: &QUEUE,
            id,
            identify: |_, _| Some(([15, 16], [17, 18])),
        }),
        None,
    )
    .unwrap();
    let service = &*storage.write(provider);
    let pair = [0usize, 1].map(|i| {
        let (cage, domain, roles) = if i == 0 {
            (&receiver, Domain::Cage, [receive_word, branch_word])
        } else {
            (&sender, Domain::Copy, [pull_word, deliver_word])
        };
        let unit = if cross {
            caller(exec, i, binding, permit, cage)
        } else {
            local(exec, i, binding, permit, cage)
        };
        let (route, request, receipt) =
            open(service, domain, unit, cage, &resources, &SLOTS[i], supplies);
        let calls = cases(i, request, receipt, route.id().words(), roles, scenario);
        (unit, route, domain, calls)
    });
    let (routes, delivered) = if let Scenario::Race(message, other, order) = scenario {
        let op = match message {
            Message::Bytes => race::Operation::Bytes,
            Message::Payload => {
                receiver.supply(supplies.segments, Fast).unwrap();
                race::Operation::Payload
            }
        };
        let (pair, won) = race::run(
            exec,
            service,
            pair.map(|(unit, route, ..)| (unit, route)),
            revoke,
            other,
            order,
            op,
        );
        assert_eq!(receiver.reference().advance_receive_retirement(), Ok(false));
        assert_eq!(
            QUEUE.peek(id, push, Fast),
            Ok(if won { QueueObservation::Empty } else { head })
        );
        (pair.map(|(_, route)| route), won)
    } else {
        let depart = |i: usize| {
            if cross {
                depart(exec, i, pair[i].0);
            } else {
                depart_local(exec, pair[i].0);
            }
        };
        let serve = |i: usize| {
            let (_, route, domain, _) = &pair[i];
            assert_eq!(
                service.service_call(*domain, route, room, dispatchers),
                Ok(true)
            );
            depart(i);
        };
        // Reserve on the receiver, then let the sender compete for that exact key.
        let mut remaining = [pair[0].3, pair[1].3];
        let mut step = |i: usize| {
            serve(i);
            remaining[i] -= 1;
        };
        admission::submit(units, room, pair[0].0).unwrap();
        depart(0);
        step(0);
        if let Some(snapshot) = &mut payload {
            assert_eq!(QUEUE.peek(id, push, Fast).unwrap(), head);
            receiver.supply(supplies.segments, Fast).unwrap();
            step(0);
            snapshot.exhaust();
        }
        admission::submit(units, room, pair[1].0).unwrap();
        depart(1);
        step(1);
        if let Some(snapshot) = &mut payload {
            snapshot.restore();
            step(0);
            step(1);
        } else if matches!(scenario, Scenario::SeparateDeck) {
            assert_eq!(QUEUE.peek(id, push, Fast).unwrap(), head);
            step(1);
        }
        assert_eq!(QUEUE.peek(id, push, Fast), Ok(QueueObservation::Empty));
        // Reap the receiver before servicing the other history. Recall and
        // route Forget need no business dispatch.
        for (i, caller) in pair.iter().enumerate() {
            for _ in 0..remaining[i] {
                serve(i);
            }
            finish(exec, caller.0);
            if i == 0 {
                // No pending receiver call. An ordinary idle service turn must
                // settle just its abandoned receive, leaving the sender's read.
                assert_eq!(
                    service.service_call(caller.2, &caller.1, room, dispatchers),
                    Ok(!forgotten)
                );
                assert_eq!(service.advance_receives(), Ok(false));
                assert_eq!(receiver.reference().advance_receive_retirement(), Ok(false));
                assert_eq!(service.advance_history(Domain::Copy), Ok(false));
            }
        }
        if matches!(scenario, Scenario::SeparateDeck) {
            super::super::user::check_sender_words();
        }
        (pair.map(|(_, route, ..)| route), true)
    };
    if let Some(snapshot) = &payload {
        if delivered {
            snapshot.delivered();
        } else {
            snapshot.queued();
        }
    }
    close(&receiver);
    assert_eq!(supplies.segments.capacity().unwrap().free, segments);
    close(&sender);
    // Serial cases close their delivery grant here. Races already settled
    // history after revocation, and must not retire the registration twice.
    assert_eq!(
        service.service_call(Domain::Copy, &routes[1], room, dispatchers),
        Ok(!forgotten && !matches!(scenario, Scenario::Race(..)))
    );
    assert_eq!(service.advance_history(Domain::Copy), Ok(false));
    for route in routes {
        retire_route(route, supplies);
    }
    pull.release().unwrap();
    push.release().unwrap();
    close(&resources);
    close(&home);
    for issuer in [r, b, d] {
        retire_role(issuer, supplies);
    }
    let returned = QUEUE_SLOT.returned().unwrap().unwrap();
    returned.take().unwrap().begin_close().unwrap();
    assert!(
        (0..64).any(|_| QUEUE.advance_close(id, Fast).unwrap() == copy::CloseProgress::Retired)
    );
    let mut cursor = RecordCursor::default();
    for _ in 0..2 {
        let RecordDiscovery::Found(root) = returned
            .discover_root(supplies.copies, &mut cursor, 64)
            .unwrap()
        else {
            panic!("missing Copy root")
        };
        root.reclaim(Fast).unwrap();
    }
    returned.retire(Fast).unwrap();
    // A refused Pull leaves the snapshot with the FIFO until queue close.
    if let Some(snapshot) = payload {
        snapshot.finish(delivered);
    }
    if matches!(scenario, Scenario::Snapshot) {
        write(
            "PASS routed Payload: full Cage and READ refusal, original FIFO, paired delivery, replay and refund\n",
        );
    } else if matches!(scenario, Scenario::SeparateDeck) {
        write(
            "PASS routed Cage/Copy: foreign word refused, original queue delivered across Decks\n",
        );
    } else if matches!(scenario, Scenario::Abandon) {
        write("PASS routed Cage/Copy: both histories retired without business Forget\n");
    }
}

// Each scenario owns the endpoint and remains responsible for its roots.
pub(super) fn issue(
    (issuer, limit): (&'static Issuer, Limit),
    home: &CageOwner,
    holder: &CageOwner,
    supplies: ServiceSupplies,
) -> (Published<Target>, Handle, BranchRevoker) {
    let init = holder.reserve_initial(1).unwrap();
    let (target, revoke) = issuer
        .publish(home.directory(), supplies.roles, holder, init, limit, Fast)
        .unwrap();
    let handles = holder.receipts().initial_result(init).unwrap().unwrap();
    let word = holder.expose_handle(handles.as_slice()[0]).unwrap();
    holder.receipts().forget(init).unwrap();
    (target, word, revoke)
}

/// The receiver remains on the original Deck. The sender can enter only on
/// its own resident hart, where the independent writable leaves are installed.
pub(super) fn caller(
    exec: &'static guest::execution::Resident,
    index: usize,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    cage: &CageOwner,
) -> UnitId {
    match index {
        0 => local(exec, index, binding, permit, cage),
        1 => other_deck::create(image(index), cage.reference()),
        _ => unreachable!(),
    }
}

pub(super) fn depart(exec: &'static guest::execution::Resident, index: usize, unit: UnitId) {
    match index {
        0 => depart_local(exec, unit),
        1 => other_deck::depart(unit),
        _ => unreachable!(),
    }
}

fn local(
    exec: &'static guest::execution::Resident,
    index: usize,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    cage: &CageOwner,
) -> UnitId {
    unsafe {
        create_user_local(
            &exec.units,
            limen_server::entry::hook::user(image(index)),
            binding,
            permit,
            cage.reference(),
        )
    }
    .unwrap()
}

pub(super) fn open(
    service: &'static Provider<1, 1, 1>,
    domain: Domain,
    unit: UnitId,
    cage: &CageOwner,
    directory: &CageOwner,
    slot: &'static RouteSlot,
    supplies: ServiceSupplies,
) -> (RouteAccess, u64, u64) {
    let receive = cage.reserve_initial(2).unwrap();
    let route = service
        .routes(domain)
        .open(
            directory,
            slot,
            supplies.routes,
            RouteTarget {
                unit,
                cage,
                receive,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let entries = cage.receipts().initial_result(receive).unwrap().unwrap();
    cage.receipts().forget(receive).unwrap();
    let [request, receipt] = entries.as_slice() else {
        panic!("expected paired route")
    };
    let word = |h| cage.expose_handle(h).unwrap().word();
    (route, word(*request), word(*receipt))
}

fn depart_local(exec: &'static guest::execution::Resident, unit: UnitId) {
    let (units, room, set) = (&exec.units, &exec.room, &exec.dispatchers);
    let call = entry::enter(units, room, set, exec.terminal)
        .unwrap()
        .unwrap();
    assert_eq!(call.unit(), unit);
    leave::vacate(units, room, set, call).unwrap();
}

pub(super) fn finish(exec: &'static guest::execution::Resident, unit: UnitId) {
    ending::finish_end(&exec.units, &exec.room, unit).unwrap();
    assert_eq!(exec.units.reap(unit), Ok(End::Returned { value: 0x759 }));
}

pub(super) fn close(cage: &CageOwner) {
    cage.begin_close().unwrap();
    assert!((0..64).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
}

pub(super) fn retire_route(route: RouteAccess, supplies: ServiceSupplies) {
    route.revoke(Fast).unwrap();
    assert!((0..32).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
    let mut cursor = RecordCursor::default();
    for _ in 0..2 {
        let RecordDiscovery::Found(root) = route
            .discover_root(supplies.routes, &mut cursor, 64)
            .unwrap()
        else {
            panic!("missing route root")
        };
        root.reclaim(Fast).unwrap();
    }
    route.retire(Fast).unwrap();
}

pub(super) fn retire_role(issuer: &'static Issuer, supplies: ServiceSupplies) {
    let returned = issuer.returned().unwrap().unwrap();
    returned.take().unwrap();
    let RecordDiscovery::Found(root) = returned
        .discover_root(supplies.roles, &mut RecordCursor::default(), 64)
        .unwrap()
    else {
        panic!("missing role root")
    };
    root.reclaim(Fast).unwrap();
    returned.retire(Fast).unwrap();
}
