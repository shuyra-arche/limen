//! Two Users with independent histories, both with and without explicit Forget.
use super::{
    Fast, OBSERVER_STACK, PAGE, PAGEABLE_INPUT, PAGEABLE_OUTPUT, ROUTE_CASES, pager_image,
    route_words, write,
};
use core::mem::{MaybeUninit, size_of_val};
use limen_server::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        copy::{self, Limits, Permit, Queue, QueueOwner, Rights},
        nest::DeckPermit,
        pend::{
            HoldingAccess, HoldingSlot, RecordCursor, RecordDiscovery, RootSupply,
            role::{Class, Issuer, Limit},
        },
        unit::End,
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
use limen_treaty::control::{FORGET, RECALL, REQUEST};
use metal::processor::treaty::user::Image;

const DONE: u64 = 4 << 16;
const BUFFER: u64 = 1 << 32;
const SPLIT: usize = 264;

// The kernel fills disjoint sections of the read-only page before admission.
// Each request ends with a separate route Forget, including failed copy-out
// after the caller has recovered the original body.
fn cases(
    index: usize,
    route: u64,
    receipt: u64,
    id: [u64; 2],
    roles: [u64; 2],
    forget: bool,
) -> u64 {
    let limit = if index == 0 { SPLIT } else { 500 - SPLIT };
    let mut cursor = 1;
    let base = unsafe { route_words().add(index * SPLIT) };
    let mut count = 0u64;
    let mut row = |header: [u64; 10], input: &[u64], output: &[u64]| {
        assert!(input.len() <= 8 && cursor + 18 + output.len() <= limit);
        unsafe {
            let start = base.add(cursor);
            start.copy_from_nonoverlapping(header.as_ptr(), 10);
            start.add(10).write_bytes(0, 8);
            start
                .add(10)
                .copy_from_nonoverlapping(input.as_ptr(), input.len());
            start
                .add(18)
                .copy_from_nonoverlapping(output.as_ptr(), output.len());
        }
        cursor += 18 + output.len();
        count += 1;
    };
    let mut seq = 0;
    let mut call = |input: &[u64], expected: &[u64]| {
        seq += 1;
        let bytes = size_of_val(expected) as u64;
        let short = bytes == 152;
        row(
            [
                REQUEST | BUFFER,
                route,
                seq,
                PAGEABLE_INPUT,
                size_of_val(input) as u64,
                PAGEABLE_OUTPUT,
                if short { 8 } else { bytes.max(8) },
                if short { DONE | 11 } else { DONE },
                bytes,
                0,
            ],
            input,
            if short { &[] } else { expected },
        );
        if short {
            row(
                [
                    RECALL | BUFFER,
                    receipt,
                    seq,
                    1,
                    PAGEABLE_OUTPUT,
                    bytes,
                    0,
                    DONE,
                    bytes,
                    0,
                ],
                &[],
                expected,
            );
        }
        row([FORGET, receipt, seq, 0, 0, 0, 0, 6 << 16, 0, 0], &[], &[]);
    };
    if index == 0 {
        let [receive, branch] = roles;
        let reserve = [1, 0, receive, branch, 3, 9, 8, 96];
        let mut body = [0; 19];
        for (i, word) in body[7..].iter_mut().enumerate() {
            *word = 0x0807_0605_0403_0201 + 0x0808_0808_0808_0808 * i as u64;
        }
        body[..7].copy_from_slice(&[2, 136, 15, 16, 17, 18, 96]);
        call(&reserve, &[1]);
        call(&[6, 0, receive, 1], &body);
        if forget {
            call(&[7, 0, receive, 1], &[]);
            call(&reserve, &[2]);
            call(&[3, 0, receive, 2], &[3]);
            call(&[7, 0, receive, 2], &[]);
        } else {
            // A late Cancel on the delivered generation sees the original winner.
            call(&[3, 0, receive, 1], &[2]);
        }
    } else {
        let [pull, deliver] = roles;
        let [lo, hi] = id;
        call(&[5, 0, pull, deliver, 1], &[1]);
        call(&[6, 0, deliver, 1, lo, hi, 1], &[2, 8, 1]);
        if forget {
            call(&[7, 0, deliver, 1, lo, hi, 1], &[]);
        }
    }
    unsafe { base.write(count) };
    seq
}

#[inline(never)]
pub(in super::super) fn check(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
) {
    static mut ROLES: [MaybeUninit<Issuer>; 3] = [const { MaybeUninit::uninit() }; 3];
    static mut SERVICES: [MaybeUninit<Provider<1, 1, 1>>; 2] = [const { MaybeUninit::uninit() }; 2];
    // The peer runs both cases once. Reuse the same issuers and resource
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
    for (forget, service) in [false, true].into_iter().zip(services) {
        run(exec, binding, permit, supplies, roles, service, forget);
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
    forget: bool,
) {
    static USERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static HOME: CageStorage = CageStorage::new();
    static RESOURCES: CageStorage = CageStorage::new();
    static SLOTS: [RouteSlot; 2] = [const { RouteSlot::new() }; 2];
    static QUEUE: Queue<1> = Queue::new();
    static QUEUE_SLOT: ObjectSlot<QueueOwner<1>> = ObjectSlot::new();
    static PUSH: HoldingSlot<Permit> = HoldingSlot::new();
    static PULL: HoldingSlot<Permit> = HoldingSlot::new();

    let (units, room, dispatchers) = (&exec.units, &exec.room, &exec.dispatchers);
    let [receiver, sender] = USERS.each_ref().map(|s| s.create().unwrap());
    let home = HOME.create().unwrap();
    let resources = RESOURCES.create().unwrap();
    let issue = |issuer: &'static Issuer, class, holder: &CageOwner| {
        let limit = Limit::new(class, 0).unwrap();
        let init = holder.reserve_initial(1).unwrap();
        let (target, _) = issuer
            .publish(home.directory(), supplies.3, holder, init, limit, Fast)
            .unwrap();
        let handles = holder.receipts().initial_result(init).unwrap().unwrap();
        let word = holder.expose_handle(handles.as_slice()[0]).unwrap().word();
        holder.receipts().forget(init).unwrap();
        (issuer, target, word)
    };
    let [r, b, d] = roles;
    let (r, receive, receive_word) = issue(r, Class::RECEIVE, &receiver);
    let (b, branch, branch_word) = issue(b, Class::BRANCH, &receiver);
    let (d, deliver, deliver_word) = issue(d, Class::DELIVER, &sender);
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
            RootSupply::new(supplies.4, &PUSH),
            Fast,
        )
        .map_err(|(_, err)| err)
        .unwrap();
    let id = owner.id();
    let (pull, _) = owner
        .issue(push, Rights::PULL, RootSupply::new(supplies.4, &PULL), Fast)
        .unwrap();
    let target = sender.reserve().unwrap();
    let handle = QUEUE
        .share_permit_to_cage(pull, &sender, target, Fast)
        .unwrap();
    sender.receipts().forget(target).unwrap();
    let pull_word = sender.expose_handle(handle).unwrap().word();
    let message: [u8; 96] = core::array::from_fn(|i| (i + 1) as u8);
    let reservation = QUEUE.reserve(id, push, 96, Fast).unwrap();
    QUEUE.publish(reservation, push, &message, Fast).unwrap();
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
        let mut image = Image {
            entry: super::super::user::delivery_entry(),
            arguments: ROUTE_CASES as usize + i * SPLIT * 8,
            readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
            ..pager_image()
        };
        if i == 1 {
            image.stack = (OBSERVER_STACK + PAGE) as usize;
            image.writable_stack = (OBSERVER_STACK as usize, image.stack);
        }
        let unit = unsafe {
            create_user_local(
                units,
                limen_server::entry::hook::user(image),
                binding,
                permit,
                cage.reference(),
            )
        }
        .unwrap();
        let receive = cage.reserve_initial(2).unwrap();
        let route = service
            .routes(domain)
            .open(
                &resources,
                &SLOTS[i],
                supplies.0,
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
        let calls = cases(
            i,
            word(*request),
            word(*receipt),
            route.id().words(),
            roles,
            forget,
        );
        (unit, route, domain, calls)
    });
    let depart = |i: usize| {
        let call = entry::enter(units, room, dispatchers, exec.terminal)
            .unwrap()
            .unwrap();
        assert_eq!(call.unit(), pair[i].0);
        leave::vacate(units, room, dispatchers, call).unwrap();
    };
    let serve = |i: usize| {
        let (_, route, domain, _) = &pair[i];
        assert_eq!(
            service.service_call(*domain, route, room, dispatchers),
            Ok(true)
        );
        depart(i);
    };
    // Park each User on its Inspect. The second request replaces the shared
    // input bytes after the first has been captured by the native entry.
    for (i, (unit, ..)) in pair.iter().enumerate() {
        admission::submit(units, room, *unit).unwrap();
        depart(i);
        serve(i);
    }
    // Reap the receiver before servicing the other history. Recall and
    // route Forget need no business dispatch.
    for (i, caller) in pair.iter().enumerate() {
        for _ in 1..caller.3 {
            serve(i);
        }
        let unit = caller.0;
        ending::finish_end(units, room, unit).unwrap();
        assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x759 }));
        if i == 0 {
            // No pending receiver call. An ordinary idle service turn must
            // settle just its abandoned receive, leaving the sender's read.
            assert_eq!(
                service.service_call(caller.2, &caller.1, room, dispatchers),
                Ok(!forget)
            );
            assert_eq!(service.advance_receives(), Ok(false));
            assert_eq!(receiver.reference().advance_receive_retirement(), Ok(false));
            assert_eq!(service.advance_history(Domain::Copy), Ok(false));
        }
    }
    let close = |cage: &CageOwner| {
        cage.begin_close().unwrap();
        assert!((0..64).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    };
    close(&receiver);
    close(&sender);
    // Only now is the non-derivable delivery grant exhausted. No new
    // user call is available to drive the final unregister.
    assert_eq!(
        service.service_call(Domain::Copy, &pair[1].1, room, dispatchers),
        Ok(!forget)
    );
    assert_eq!(service.advance_history(Domain::Copy), Ok(false));
    for (_, route, ..) in pair {
        route.revoke(Fast).unwrap();
        assert!((0..32).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        for _ in 0..2 {
            let RecordDiscovery::Found(root) =
                route.discover_root(supplies.0, &mut cursor, 64).unwrap()
            else {
                panic!("missing route root")
            };
            root.reclaim(Fast).unwrap();
        }
        route.retire(Fast).unwrap();
    }
    pull.release().unwrap();
    push.release().unwrap();
    close(&resources);
    close(&home);
    for issuer in [r, b, d] {
        let returned = issuer.returned().unwrap().unwrap();
        returned.take().unwrap();
        let RecordDiscovery::Found(root) = returned
            .discover_root(supplies.3, &mut RecordCursor::default(), 64)
            .unwrap()
        else {
            panic!("missing role root")
        };
        root.reclaim(Fast).unwrap();
        returned.retire(Fast).unwrap();
    }
    let returned = QUEUE_SLOT.returned().unwrap().unwrap();
    returned.take().unwrap().begin_close().unwrap();
    assert!(
        (0..64).any(|_| QUEUE.advance_close(id, Fast).unwrap() == copy::CloseProgress::Retired)
    );
    let mut cursor = RecordCursor::default();
    for _ in 0..2 {
        let RecordDiscovery::Found(root) =
            returned.discover_root(supplies.4, &mut cursor, 64).unwrap()
        else {
            panic!("missing Copy root")
        };
        root.reclaim(Fast).unwrap();
    }
    returned.retire(Fast).unwrap();
    if !forget {
        write("PASS routed Cage/Copy: both histories retired without business Forget\n");
    }
}
