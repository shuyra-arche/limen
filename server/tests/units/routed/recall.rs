use super::{
    BOOT_INPUT, Fast, OBSERVER_CASES, OBSERVER_STACK, PAGE, PendPool, ROUTE_CASES, RouteGrant,
    pager_image, set_case_table, submit_entry, write,
};

#[inline(never)]
pub(in super::super) fn check_recall_wait(
    execution: &'static guest::execution::Resident,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::mapping::DeckPermit>,
    records: &'static PendPool<RouteGrant>,
) {
    use limen_treaty::control::{FORGET, RECALL, REQUEST};
    use {
        limen_server::{
            basis::{
                cage::{CageStorage, CloseProgress, ObjectProgress},
                pend::{RecordCursor, RecordDiscovery},
                room,
                unit::End,
            },
            cross::{
                admission,
                continuation::ending,
                founding::create_user_local,
                holding::CageSource,
                occupancy::{entry, leave},
            },
            units::{
                execution::ExecutionProvider,
                request::{DispatchError, ReceiptRights, RouteSlot, RouteTarget},
            },
        },
        metal::processor::treaty::user::Image,
    };
    static ISSUER: CageStorage = CageStorage::new();
    static CALLER: CageStorage = CageStorage::new();
    static OBSERVER: CageStorage = CageStorage::new();
    static ROUTE: RouteSlot = RouteSlot::new();

    let issuer = ISSUER.create().unwrap();
    let caller = CALLER.create().unwrap();
    let observer = OBSERVER.create().unwrap();
    let image = Image {
        entry: submit_entry(),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let requestor = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            caller.reference(),
        )
    }
    .unwrap();
    let watcher = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(Image {
                stack: (OBSERVER_STACK + PAGE) as usize,
                writable_stack: (OBSERVER_STACK as usize, (OBSERVER_STACK + PAGE) as usize),
                arguments: OBSERVER_CASES as usize,
                ..image
            }),
            binding,
            permit,
            observer.reference(),
        )
    }
    .unwrap();
    let provider = ExecutionProvider::new(&execution.units).unwrap();
    let receive = caller.reserve_initial(2).unwrap();
    let watch = observer.reserve_initial(1).unwrap();
    // Neither a duplicate audience nor a different Unit presented with
    // the caller's Cage can consume any part of the publication.
    let wrong = caller.reserve_initial(1).unwrap();
    for (unit, cage, receive_observer) in [(requestor, &observer, watch), (watcher, &caller, wrong)]
    {
        assert!(matches!(
            provider.routes().open_with_observer(
                &issuer,
                &ROUTE,
                records,
                RouteTarget {
                    unit: requestor,
                    cage: &caller,
                    receive,
                    rights: ReceiptRights::FULL
                },
                RouteTarget {
                    unit,
                    cage,
                    receive: receive_observer,
                    rights: ReceiptRights::STATUS
                },
                Fast,
            ),
            Err(limen_server::units::request::Error::Denied)
        ));
        assert!(caller.receipts().initial_result(receive).unwrap().is_none());
        assert!(observer.receipts().initial_result(watch).unwrap().is_none());
    }
    caller.receipts().cancel(wrong).unwrap();
    caller.receipts().forget(wrong).unwrap();
    let (route, revoke) = provider
        .routes()
        .open_with_observer(
            &issuer,
            &ROUTE,
            records,
            RouteTarget {
                unit: requestor,
                cage: &caller,
                receive,
                rights: ReceiptRights::FULL,
            },
            RouteTarget {
                unit: watcher,
                cage: &observer,
                receive: watch,
                rights: ReceiptRights::STATUS,
            },
            Fast,
        )
        .unwrap();

    let caller_slots = caller.receipts().initial_result(receive).unwrap().unwrap();
    let observer_slots = observer.receipts().initial_result(watch).unwrap().unwrap();
    caller.receipts().forget(receive).unwrap();
    observer.receipts().forget(watch).unwrap();
    let request = caller
        .expose_handle(caller_slots.as_slice()[0])
        .unwrap()
        .word();
    let receipt = caller
        .expose_handle(caller_slots.as_slice()[1])
        .unwrap()
        .word();
    let observation = observer
        .expose_handle(observer_slots.as_slice()[0])
        .unwrap()
        .word();
    const DONE: u64 = 4 << 16;
    const FORGOTTEN: u64 = 6 << 16;
    const BUFFER_REQUEST: u64 = REQUEST | (1 << 32);
    const BUFFER_RECALL: u64 = RECALL | (1 << 32);

    set_case_table(
        ROUTE_CASES,
        &[
            [
                BUFFER_REQUEST,
                request,
                1,
                BOOT_INPUT,
                16,
                0,
                0,
                DONE | 11,
                40,
                0,
            ],
            [FORGET, receipt, 1, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            [RECALL, receipt, 1, 0, 0, 0, 0, 7, 0, 0],
            [
                BUFFER_REQUEST,
                request,
                2,
                BOOT_INPUT,
                16,
                0,
                0,
                (7 << 16) | 5,
                0,
                0,
            ],
            [BUFFER_RECALL, receipt, 2, 1, 0, 0, 0, 7 << 16, 0, 0],
            [REQUEST, 0, 1, 1, 0, 0, 0, DONE, 0, 0],
            [BUFFER_REQUEST, request, 2, BOOT_INPUT, 16, 0, 0, 13, 0, 0],
            [RECALL, receipt, 2, 1, 0, 0, 0, DONE | 11, 40, 0],
            [FORGET, receipt, 2, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            // Shut after publication rejects Inspect. The short output
            // preserves Rejected, and the Receipt still reports Closed.
            [
                BUFFER_REQUEST,
                request,
                3,
                BOOT_INPUT,
                16,
                0,
                0,
                (3 << 16) | 11,
                16,
                0,
            ],
            [RECALL, receipt, 3, 0, 0, 0, 0, 3 << 16, 9, 0],
            [FORGET, receipt, 3, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        ],
        OBSERVER_CASES,
    );
    set_case_table(
        OBSERVER_CASES,
        &[
            [FORGET, observation, 1, 0, 0, 0, 0, 3, 0, 0],
            [RECALL, observation, 1, 0, 0, 0, 0, 1 << 16, 0, 0],
            [BUFFER_RECALL, observation, 1, 1, 0, 0, 0, DONE, 0, 0],
            [RECALL, observation, 2, 1, 0, 0, 0, 3, 0, 0],
            [RECALL, observation, 2, 0, 0, 0, 0, 3, 0, 0],
        ],
        BOOT_INPUT,
    );

    let enter = || {
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
    };
    let depart = |unit| {
        let occupied = enter().unwrap().unwrap();
        assert_eq!(occupied.unit(), unit);
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
        occupied
    };
    let commit = || provider.commit_call(&route, &execution.room, &execution.dispatchers);
    let recover = || {
        provider
            .routes()
            .deliver_call(&route, &execution.room, &execution.dispatchers)
    };
    admission::submit(&execution.units, &execution.room, requestor).unwrap();
    let first = depart(requestor);
    admission::submit(&execution.units, &execution.room, watcher).unwrap();
    let observation_park = depart(watcher);
    assert_ne!(first, observation_park);
    assert_eq!(
        execution.units.lifecycle(watcher),
        Ok(limen_server::basis::unit::Lifecycle::Living)
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(enter(), Ok(None));
    assert_eq!(commit(), Ok(true));
    assert_eq!(commit(), Ok(false));
    assert_eq!(recover(), Ok(true));
    // The caller forgets before the observer acquires its already reserved result.
    depart(requestor);
    assert_eq!(commit(), Ok(false));
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    let second = depart(requestor);
    assert_ne!(first, second);

    let revoked = depart(watcher);
    assert_ne!(observation_park, revoked);
    revoke.revoke().unwrap();
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    depart(watcher);
    ending::finish_end(&execution.units, &execution.room, watcher).unwrap();
    assert_eq!(
        execution.units.reap(watcher),
        Ok(End::Returned { value: 0x759 })
    );
    provider
        .routes()
        .withdraw_call(&route, &execution.room, second)
        .unwrap();
    assert_eq!(
        provider
            .routes()
            .withdraw_call(&route, &execution.room, second),
        Err(DispatchError::Room(room::Error::Gone))
    );
    assert_eq!(commit(), Ok(true));
    assert_eq!(recover(), Ok(false));
    admission::submit(&execution.units, &execution.room, requestor).unwrap();
    let third = depart(requestor);
    assert_ne!(third, second);
    route.shut(Fast).unwrap();
    assert_eq!(commit(), Ok(true));
    assert_eq!(commit(), Ok(false));
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    depart(requestor);
    ending::finish_end(&execution.units, &execution.room, requestor).unwrap();
    assert_eq!(
        execution.units.reap(requestor),
        Ok(End::Returned { value: 0x759 })
    );

    for (cage, handles) in [(&caller, caller_slots), (&observer, observer_slots)] {
        let source = CageSource::from_owner(cage);
        for handle in handles.as_slice() {
            source.release(*handle, Fast).unwrap();
        }
    }
    route.revoke(Fast).unwrap();
    assert!((0..16).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
    let mut cursor = RecordCursor::default();
    for _ in 0..3 {
        let RecordDiscovery::Found(root) = route.discover_root(records, &mut cursor, 64).unwrap()
        else {
            panic!("missing original route root");
        };
        root.reclaim(Fast).unwrap();
    }
    route.retire(Fast).unwrap();
    for cage in [&caller, &observer, &issuer] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS Recall Wait: independent User Park, shared result after Forget, and revoked observation settled\n",
    );
}
