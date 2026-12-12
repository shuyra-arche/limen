use super::{
    BOOT_INPUT, BOOT_OUTPUT, Current, Fast, PAGE, PendPool, ROUTE_CASES, RouteGrant, UnitPermit,
    pager_image, route_words, stack_alias, submit_entry, write,
};

#[inline(never)]
pub(in super::super) fn check_submit(
    execution: &'static guest::execution::Resident,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::nest::DeckPermit>,
    supplies: (&'static PendPool<RouteGrant>, &'static PendPool<UnitPermit>),
) {
    use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use limen_treaty::control::{FORGET, RECALL, REQUEST};
    use {
        limen_server::{
            basis::{
                cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
                pend::{HoldingSlot, RecordCursor, RecordDiscovery, RootSupply},
                room,
                unit::{End, Lifecycle, UnitCustody, UnitPermit, UnitRights},
            },
            cross::{
                admission,
                continuation::ending,
                founding::{create_user_local, create_with_context_permit},
                holding::{CageSource, unit::transfer_permit_to_cage},
                occupancy::{entry, leave},
            },
            units::{
                execution::ExecutionProvider,
                request::{DispatchError, ReceiptRights, RouteSlot, RouteTarget},
            },
        },
        metal::processor::treaty::user::Image,
    };

    static RAN: AtomicUsize = AtomicUsize::new(0);
    fn task(_: &mut Current) -> u64 {
        assert_eq!(RAN.fetch_add(1, Relaxed), 0);
        0x761
    }

    static ISSUER: CageStorage = CageStorage::new();
    static CONSUMER: CageStorage = CageStorage::new();
    static SUBJECTS: CageStorage = CageStorage::new();
    static SUBJECT: ObjectSlot<UnitCustody> = ObjectSlot::new();
    static ROUTE: RouteSlot = RouteSlot::new();
    static STATUS_ROUTE: RouteSlot = RouteSlot::new();
    static SUBMIT: HoldingSlot<UnitPermit> = HoldingSlot::new();
    static INSPECT: HoldingSlot<UnitPermit> = HoldingSlot::new();

    let issuer = ISSUER.create().unwrap();
    let consumer = CONSUMER.create().unwrap();
    let subjects = SUBJECTS.create().unwrap();
    let (route_records, subject_records) = supplies;
    let image = Image {
        entry: submit_entry(),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let caller = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            consumer.reference(),
        )
    }
    .unwrap();
    let original =
        unsafe { create_with_context_permit(&execution.units, task, binding, permit, None) }
            .unwrap();
    let subject = execution
        .units
        .publish_in(original, subjects.directory(), &SUBJECT, Fast)
        .unwrap();
    let provider = ExecutionProvider::new(&execution.units).unwrap();
    let receive = consumer.reserve_initial(2).unwrap();
    let route = provider
        .routes()
        .open(
            &issuer,
            &ROUTE,
            route_records,
            RouteTarget {
                unit: caller,
                cage: &consumer,
                receive,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let handles = consumer
        .receipts()
        .initial_result(receive)
        .unwrap()
        .unwrap();
    consumer.receipts().forget(receive).unwrap();
    let route_word = consumer
        .expose_handle(handles.as_slice()[0])
        .unwrap()
        .word();
    let receipt = consumer
        .expose_handle(handles.as_slice()[1])
        .unwrap()
        .word();
    let install = |rights, storage| {
        let (permit, _) = subject
            .issue_permit(
                &execution.units,
                rights,
                RootSupply::new(subject_records, storage),
                Fast,
            )
            .unwrap();
        let position = consumer.reserve().unwrap();
        let handle =
            transfer_permit_to_cage(&execution.units, permit, &consumer, position, Fast).unwrap();
        consumer.receipts().forget(position).unwrap();
        (handle, consumer.expose_handle(handle).unwrap().word())
    };
    let (submit_handle, submit) = install(UnitRights::SUBMIT, &SUBMIT);
    let (inspect_handle, inspect) = install(UnitRights::INSPECT, &INSPECT);
    // Creation has already committed. A rejected Submit cannot consume
    // the original management grant or make the caller create a new Unit.
    use limen_server::cross::inspection::{Inspection, inspect_with_permit};
    let management = (CageSource::from_owner(&consumer), inspect_handle);
    assert_eq!(
        admission::submit_with_permit(&execution.units, &execution.room, management, Fast),
        Err(admission::Error::Denied)
    );
    assert_eq!(
        inspect_with_permit(&execution.units, management, Fast),
        Ok(Inspection::Live)
    );
    assert_eq!(execution.units.lifecycle(original), Ok(Lifecycle::Living));
    assert_eq!(RAN.load(Relaxed), 0);
    const UNPUBLISHED: u64 = 7 << 16;
    const DONE: u64 = 4 << 16;
    const FORGOTTEN: u64 = 6 << 16;
    const BUFFER_REQUEST: u64 = REQUEST | (1 << 32);
    const BUFFER_RECALL: u64 = RECALL | (1 << 32);
    let [low, high] = route.id().words();
    let alias = stack_alias() + 64;
    let cases = [
        [REQUEST, route_word, 0, 4, submit, 0, 0, 9, 0, 0],
        [REQUEST, route_word, 2, 4, submit, 0, 0, 9, 0, 0],
        [RECALL, receipt, 0, 0, 0, 0, 0, 9, 0, 0],
        [RECALL, receipt, 2, 1, 0, 0, 0, 9, 0, 0],
        [FORGET, receipt, 1, 0, 0, 0, 0, 9, 0, 0],
        [REQUEST, route_word, 1, 4, 0, 0, 0, UNPUBLISHED | 2, 0, 0],
        [RECALL, receipt, 1, 1, 0, 0, 0, UNPUBLISHED, 0, 0],
        [REQUEST, route_word, 1, 4, submit, 0, 0, DONE, 0, 0],
        // Replaying with the inspect-only handle cannot replace a successful Submit.
        [REQUEST, route_word, 1, 4, inspect, 0, 0, 8, 0, 0],
        [REQUEST, route_word, 1, 0, 0, 5, 9, 8, 0, 0],
        [
            REQUEST,
            route_word,
            2,
            4,
            submit,
            0,
            0,
            UNPUBLISHED | 5,
            0,
            0,
        ],
        [RECALL, receipt, 1, 0, 0, 0, 0, DONE, 0, 0],
        [RECALL, receipt, 1, 1, 0, 0, 0, DONE, 0, 0],
        [FORGET, receipt, 1, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [FORGET, receipt, 1, 0, 0, 0, 0, 7, 0, 0],
        [RECALL, receipt, 1, 0, 0, 0, 0, 7, 0, 0],
        [REQUEST, route_word, 1, 0, 0, 5, 9, 7, 0, 0],
        [REQUEST, route_word, 2, 4, inspect, 0, 0, 13, 0, 0],
        // Nor can the real submit authority repair an already rejected request.
        [REQUEST, route_word, 2, 4, submit, 0, 0, 8, 0, 0],
        [RECALL, receipt, 2, 0, 0, 0, 0, 3 << 16, 2, 0],
        [FORGET, receipt, 2, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [RECALL, receipt, 0, 2, route_word, 7, 1, 0, low, high],
        [
            BUFFER_REQUEST,
            route_word,
            3,
            BOOT_INPUT + 8,
            16,
            BOOT_OUTPUT,
            40,
            UNPUBLISHED | 10,
            0,
            0,
        ],
        [RECALL, receipt, 3, 0, 0, 0, 0, UNPUBLISHED, 0, 0],
        [
            BUFFER_REQUEST,
            route_word,
            3,
            BOOT_INPUT,
            16,
            BOOT_OUTPUT,
            16,
            DONE | 11,
            40,
            0,
        ],
        [BUFFER_REQUEST, route_word, 3, u64::MAX, 3, 1, 5, 8, 0, 0],
        [RECALL, receipt, 3, 0, 0, 0, 0, DONE | 11, 40, 0],
        [BUFFER_RECALL, receipt, 3, 0, alias, 40, 0, DONE | 10, 0, 0],
        [
            BUFFER_RECALL,
            receipt,
            3,
            0,
            BOOT_OUTPUT,
            40,
            0,
            DONE,
            40,
            0,
        ],
        [FORGET, receipt, 3, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [BUFFER_RECALL, receipt, 3, 0, BOOT_OUTPUT, 40, 0, 7, 0, 0],
        [BUFFER_REQUEST, route_word, 3, u64::MAX, 3, 1, 5, 7, 0, 0],
        [
            BUFFER_REQUEST,
            route_word,
            4,
            BOOT_INPUT,
            16,
            BOOT_OUTPUT,
            40,
            DONE,
            40,
            0,
        ],
        [
            BUFFER_RECALL,
            receipt,
            4,
            1,
            BOOT_OUTPUT,
            40,
            0,
            DONE,
            40,
            0,
        ],
        [FORGET, receipt, 4, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        [REQUEST, route_word, 5, 4, submit, 0, 0, 3 << 16, 2, 0],
        [RECALL, receipt, 5, 0, 0, 0, 0, 3, 0, 0],
    ];
    let table = |cases: &[[u64; 10]], expected: [u64; 5]| {
        assert!(56 + cases.len() as u64 * 80 <= BOOT_INPUT - ROUTE_CASES);
        let words = route_words();
        unsafe {
            words.write(ROUTE_CASES + 56);
            words.add(1).write(cases.len() as u64);
            words.add(2).cast::<[u64; 5]>().write(expected);
            words
                .add(7)
                .cast::<[u64; 10]>()
                .copy_from_nonoverlapping(cases.as_ptr(), cases.len());
        }
    };
    table(&cases, [low, high, 4097, 1 << 16, 1]);
    let depart = |unit| {
        let occupied = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        occupied
    };
    let vacate = |occupied| {
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap()
    };
    let service = || provider.service_call(&route, &execution.room, &execution.dispatchers);
    admission::submit(&execution.units, &execution.room, caller).unwrap();
    let first = depart(caller);
    assert_eq!(RAN.load(Relaxed), 0);
    assert_eq!(service(), Err(DispatchError::Room(room::Error::Busy)));
    vacate(first);
    assert_eq!(
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    let commit = || provider.commit_call(&route, &execution.room, &execution.dispatchers);
    let recover = || {
        provider
            .routes()
            .deliver_call(&route, &execution.room, &execution.dispatchers)
    };
    // Another provider on the same pool cannot commit or recover this request.
    let other = ExecutionProvider::new(&execution.units).unwrap();
    let refused = Err(DispatchError::Route(
        limen_server::units::request::Error::Denied,
    ));
    assert_eq!(
        other.commit_call(&route, &execution.room, &execution.dispatchers),
        refused
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(commit(), Ok(true));
    assert_eq!(
        other
            .routes()
            .deliver_call(&route, &execution.room, &execution.dispatchers),
        refused
    );
    assert_eq!(commit(), Ok(false));

    // Submit is already effective while the original caller remains parked.
    vacate(depart(original));
    assert_eq!(RAN.load(Relaxed), 1);
    ending::finish_end(&execution.units, &execution.room, original).unwrap();
    assert_eq!(
        execution.units.lifecycle(original),
        Ok(Lifecycle::Ended(End::Returned { value: 0x761 }))
    );

    assert_eq!(
        entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    let second = depart(caller);
    assert_ne!(first, second);
    vacate(second);
    // A late withdrawal for the previous return cannot detach this Park.
    assert_eq!(
        provider
            .routes()
            .withdraw_call(&route, &execution.room, first),
        Err(DispatchError::Room(room::Error::Gone))
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(commit(), Ok(true));
    assert_eq!(commit(), Ok(false));
    // Withdrawing a resolved return interrupts the caller. Replay and
    // Recall below must still see the original permission refusal.
    provider
        .routes()
        .withdraw_call(&route, &execution.room, second)
        .unwrap();
    assert_eq!(recover(), Ok(false));
    assert_eq!(service(), Ok(false));
    admission::submit(&execution.units, &execution.room, caller).unwrap();

    let third = depart(caller);
    assert_ne!(third, second);
    vacate(third);
    assert_eq!(service(), Ok(true));
    assert_eq!(service(), Ok(false));

    let fourth = depart(caller);
    assert_ne!(fourth, third);
    vacate(fourth);
    assert_eq!(service(), Ok(true));
    assert_eq!(service(), Ok(false));

    let fifth = depart(caller);
    assert_ne!(fifth, fourth);
    vacate(fifth);
    route.revoke(Fast).unwrap();
    assert!((0..16).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
    assert_eq!(
        route.retire(Fast),
        Err(limen_server::units::request::Error::Cage(
            limen_server::basis::cage::Error::Pending
        ))
    );
    assert_eq!(service(), Ok(true));
    assert_eq!(service(), Ok(false));
    vacate(depart(caller));
    assert_eq!(RAN.load(Relaxed), 1);
    ending::finish_end(&execution.units, &execution.room, caller).unwrap();
    assert_eq!(
        execution.units.reap(caller),
        Ok(End::Returned { value: 0x759 })
    );

    let source = CageSource::from_owner(&consumer);
    for handle in handles
        .as_slice()
        .iter()
        .copied()
        .chain([submit_handle, inspect_handle])
    {
        source.release(handle, Fast).unwrap();
    }
    assert_eq!(
        subject.reap(&execution.units, Fast),
        Ok(End::Returned { value: 0x761 })
    );
    subject.publication().revoke(Fast).unwrap();
    assert!(
        (0..16).any(|_| subject.publication().advance(Fast).unwrap() == ObjectProgress::Detached)
    );
    let mut cursor = RecordCursor::default();
    let mut retired = 0;
    for _ in 0..16 {
        match subject
            .publication()
            .discover_root(subject_records, &mut cursor, 64)
            .unwrap()
        {
            RecordDiscovery::Found(root) => {
                root.reclaim(Fast).unwrap();
                retired += 1;
            }
            RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    assert_eq!(retired, 2);
    let returned = SUBJECT.returned().unwrap().unwrap();
    assert_eq!(returned.take().unwrap().unit(), original);
    returned.retire(Fast).unwrap();

    let retire = |access: &limen_server::units::request::RouteAccess| {
        let mut cursor = RecordCursor::default();
        let mut retired = 0;
        for _ in 0..16 {
            match access
                .discover_root(route_records, &mut cursor, 64)
                .unwrap()
            {
                RecordDiscovery::Found(root) => {
                    root.reclaim(Fast).unwrap();
                    retired += 1;
                }
                RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        assert_eq!(retired, 2);
        access.retire(Fast).unwrap();
    };
    retire(&route);

    // Exercise the restricted Receipt on a separately published User
    // binding without increasing the original Cage's four prepaid slots.
    let observer = unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            consumer.reference(),
        )
    }
    .unwrap();
    let status_receive = consumer.reserve_initial(2).unwrap();
    let status = provider
        .routes()
        .open(
            &issuer,
            &STATUS_ROUTE,
            route_records,
            RouteTarget {
                unit: observer,
                cage: &consumer,
                receive: status_receive,
                rights: ReceiptRights::STATUS,
            },
            Fast,
        )
        .unwrap();
    let status_handles = consumer
        .receipts()
        .initial_result(status_receive)
        .unwrap()
        .unwrap();
    consumer.receipts().forget(status_receive).unwrap();
    let status_route = consumer
        .expose_handle(status_handles.as_slice()[0])
        .unwrap()
        .word();
    let status_receipt = consumer
        .expose_handle(status_handles.as_slice()[1])
        .unwrap()
        .word();
    table(
        &[
            [RECALL, status_receipt, 0, 2, status_route, 7, 1, 3, 0, 0],
            [RECALL, status_receipt, 1, 0, 0, 0, 0, UNPUBLISHED, 0, 0],
            [
                BUFFER_REQUEST,
                status_route,
                1,
                BOOT_INPUT,
                16,
                0,
                0,
                DONE | 11,
                40,
                0,
            ],
            [BUFFER_RECALL, status_receipt, 1, 0, 0, 0, 0, DONE, 0, 0],
            [
                BUFFER_RECALL,
                status_receipt,
                1,
                0,
                BOOT_OUTPUT,
                40,
                0,
                2,
                0,
                0,
            ],
            [RECALL, status_receipt, 1, 0, 0, 0, 0, DONE, 0, 0],
            [FORGET, status_receipt, 1, 0, 0, 0, 0, 3, 0, 0],
        ],
        [0; 5],
    );
    admission::submit(&execution.units, &execution.room, observer).unwrap();
    let observing = depart(observer);
    vacate(observing);
    assert_eq!(
        provider.service_call(&status, &execution.room, &execution.dispatchers),
        Ok(true)
    );
    assert_eq!(
        provider.service_call(&status, &execution.room, &execution.dispatchers),
        Ok(false)
    );
    let resumed = depart(observer);
    assert_ne!(resumed, observing);
    vacate(resumed);
    ending::finish_end(&execution.units, &execution.room, observer).unwrap();
    assert_eq!(
        execution.units.reap(observer),
        Ok(End::Returned { value: 0x759 })
    );
    for handle in status_handles.as_slice() {
        source.release(*handle, Fast).unwrap();
    }
    status.revoke(Fast).unwrap();
    assert!((0..16).any(|_| status.advance(Fast).unwrap() == ObjectProgress::Detached));
    retire(&status);
    for cage in [&consumer, &issuer, &subjects] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS routed User Submit: real Call leave, one admitted Unit, replay, Recall, Forget and detached return\n",
    );
    write(
        "PASS routed User InspectRoute: exact U-mode result, size, address, retained Recall, status-only, replay and Forget\n",
    );
}
