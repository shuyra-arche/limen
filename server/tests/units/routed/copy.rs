//! Two ordinary User waits observe the same FIFO without reserving it.
use super::{
    BOOT_INPUT, Fast, OBSERVER_CASES, OBSERVER_STACK, PAGE, ROUTE_CASES, pager_image,
    set_case_table, submit_entry, write,
};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        copy::{
            self, CopyWaits, Limits, Permit, PullOutcome, PullSlot, Queue, QueueObservation,
            QueueOwner, Rights,
        },
        pend::{HoldingSlot, RecordCursor, RecordDiscovery, RootSupply},
        unit::End,
    },
    cross::{
        admission,
        continuation::ending,
        founding::create_user_local,
        holding::CageSource,
        message::Error as DeliveryError,
        occupancy::{entry, leave},
    },
    units::{
        communication::sign::SignProvider,
        request::{ReceiptRights, RouteSlot, RouteTarget},
    },
};
use limen_treaty::control::{FORGET, REQUEST};
use metal::processor::treaty::user::Image;

#[inline(never)]
pub(in super::super) fn check(
    exec: &'static guest::execution::Resident,
    input: &super::super::shared::Peer,
) {
    static HOME: CageStorage = CageStorage::new();
    static USERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static ISSUERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static SLOTS: [RouteSlot; 2] = [const { RouteSlot::new() }; 2];
    static QUEUE: Queue<1> = Queue::new();
    static WAITS: CopyWaits<2> = CopyWaits::new();
    static QUEUE_SLOT: ObjectSlot<QueueOwner<1>> = ObjectSlot::new();
    static PUSH: HoldingSlot<Permit> = HoldingSlot::new();
    static PULL: [HoldingSlot<Permit>; 2] = [const { HoldingSlot::new() }; 2];
    static CLAIMS: [PullSlot; 2] = [const { PullSlot::new() }; 2];
    static mut SERVICE: MaybeUninit<SignProvider<1, 2>> = MaybeUninit::uninit();
    let (units, room, dispatchers) = (&exec.units, &exec.room, &exec.dispatchers);
    let routes = input.service_supplies.routes;
    let records = input.service_supplies.copies;
    let home = HOME.create().unwrap();
    let (owner, push, _) = QUEUE
        .create(Limits {
            message_bytes: 4,
            queued_bytes: 4,
        })
        .unwrap()
        .publish_in(
            home.directory(),
            &QUEUE_SLOT,
            Rights::PUSH.union(Rights::PEEK),
            RootSupply::new(records, &PUSH),
            Fast,
        )
        .map_err(|(_, err)| err)
        .unwrap();
    let id = owner.id();
    let service = unsafe {
        &*(&mut *(&raw mut SERVICE))
            .write(SignProvider::for_pull(units, &QUEUE, id, &WAITS).unwrap())
    };
    let base = Image {
        entry: submit_entry(),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let pair = [0usize, 1].map(|index| {
        let cage = USERS[index].create().unwrap();
        let issuer = ISSUERS[index].create().unwrap();
        let image = if index == 0 {
            base
        } else {
            Image {
                stack: (OBSERVER_STACK + PAGE) as usize,
                writable_stack: (OBSERVER_STACK as usize, (OBSERVER_STACK + PAGE) as usize),
                arguments: OBSERVER_CASES as usize,
                ..base
            }
        };
        let unit = unsafe {
            create_user_local(
                units,
                limen_server::entry::hook::user(image),
                input.binding,
                input.permit,
                cage.reference(),
            )
        }
        .unwrap();
        let (pull, _) = owner
            .issue(
                push,
                Rights::PULL,
                RootSupply::new(records, &PULL[index]),
                Fast,
            )
            .unwrap();
        let receive = cage.reserve().unwrap();
        let handle = QUEUE
            .share_permit_to_cage(pull, &cage, receive, Fast)
            .unwrap();
        cage.receipts().forget(receive).unwrap();
        let receive = cage.reserve_initial(2).unwrap();
        let route = service
            .routes()
            .open(
                &issuer,
                &SLOTS[index],
                routes,
                RouteTarget {
                    unit,
                    cage: &cage,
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
        set_case_table(
            image.arguments as u64,
            &[
                [
                    REQUEST,
                    word(*request),
                    1,
                    4,
                    word(handle),
                    0,
                    0,
                    4 << 16,
                    1,
                    0,
                ],
                [FORGET, word(*receipt), 1, 0, 0, 0, 0, 6 << 16, 0, 0],
            ],
            if index == 0 {
                OBSERVER_CASES
            } else {
                BOOT_INPUT
            },
        );
        (
            unit,
            route,
            cage,
            issuer,
            pull,
            [handle, *request, *receipt],
        )
    });
    let depart = || {
        let call = entry::enter(units, room, dispatchers, exec.terminal)
            .unwrap()
            .unwrap();
        leave::vacate(units, room, dispatchers, call).unwrap();
        call.unit()
    };
    for (unit, route, ..) in &pair {
        admission::submit(units, room, *unit).unwrap();
        assert_eq!(depart(), *unit);
        assert_eq!(service.admit_call(route, room, dispatchers), Ok(true));
        assert_eq!(service.recover_call(route, room, dispatchers), Ok(false));
    }
    assert_eq!(
        entry::enter(units, room, dispatchers, exec.terminal),
        Ok(None)
    );
    let reservation = QUEUE.reserve(id, push, 4, Fast).unwrap();
    let message = QUEUE.publish(reservation, push, b"same", Fast).unwrap();
    // Neither wait may consume the message. Both Users must see Event(0).
    for (_, route, ..) in &pair {
        assert_eq!(service.recover_call(route, room, dispatchers), Ok(true));
        assert_eq!(service.recover_call(route, room, dispatchers), Ok(false));
        assert_eq!(
            QUEUE.peek(id, push, Fast),
            Ok(QueueObservation::Ready { message, length: 4 })
        );
    }
    for _ in 0..2 {
        let unit = depart();
        assert!(pair.iter().any(|p| p.0 == unit));
        ending::finish_end(units, room, unit).unwrap();
        assert_eq!(units.reap(unit), Ok(End::Returned { value: 0x759 }));
    }
    let [a, b] = &pair;
    let first = a.2.reserve_bytes(id, 4).unwrap();
    let second = b.2.reserve_bytes(id, 4).unwrap();
    let winner = QUEUE.claim(id, a.4, &a.2, first, &CLAIMS[0], Fast).unwrap();
    assert!(matches!(
        QUEUE.claim(id, b.4, &b.2, second, &CLAIMS[1], Fast),
        Err(DeliveryError::Copy(copy::Error::Busy))
    ));
    assert_eq!(QUEUE.receive(winner, Fast), Ok(PullOutcome::Delivered));
    assert_eq!(
        a.2.receipts().bytes_result(first).unwrap().unwrap().message,
        message
    );
    assert!(CLAIMS[1].current().unwrap().is_none());
    assert!(b.2.receipts().bytes_result(second).unwrap().is_none());
    assert_eq!(
        a.2.receipts()
            .bytes_result(first)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"same"
    );
    winner.forget().unwrap();
    a.2.receipts().forget(first).unwrap();
    b.2.receipts().cancel(second).unwrap();
    b.2.receipts().forget(second).unwrap();
    for (_, route, cage, issuer, pull, handles) in pair {
        for h in handles {
            CageSource::from_owner(&cage).release(h, Fast).unwrap();
        }
        pull.release().unwrap();
        route.revoke(Fast).unwrap();
        assert!((0..32).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        for _ in 0..2 {
            let RecordDiscovery::Found(record) =
                route.discover_root(routes, &mut cursor, 64).unwrap()
            else {
                panic!("missing route root")
            };
            record.reclaim(Fast).unwrap();
        }
        route.retire(Fast).unwrap();
        for original in [&cage, &issuer] {
            original.begin_close().unwrap();
            assert!(
                (0..32).any(|_| original.advance_close(Fast).unwrap() == CloseProgress::Retired)
            );
        }
    }
    push.release().unwrap();
    home.begin_close().unwrap();
    assert!((0..64).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let returned = QUEUE_SLOT.returned().unwrap().unwrap();
    returned.take().unwrap().begin_close().unwrap();
    assert!(
        (0..64).any(|_| QUEUE.advance_close(id, Fast).unwrap() == copy::CloseProgress::Retired)
    );
    let mut cursor = RecordCursor::default();
    for _ in 0..3 {
        let RecordDiscovery::Found(record) =
            returned.discover_root(records, &mut cursor, 64).unwrap()
        else {
            panic!("missing Copy root")
        };
        record.reclaim(Fast).unwrap();
    }
    returned.retire(Fast).unwrap();
    write("PASS routed Copy: two User Wait events, one Claim, one independent byte receipt\n");
}
