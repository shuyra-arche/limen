//! The native User calls a different Treaty, whose original Tock outlives admission.

use core::mem::MaybeUninit;

use limen_treaty::control::{FORGET, RECALL, REQUEST};
use {
    limen_server::{
        basis::{
            cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
            mapping::DeckPermit,
            pend::{
                HoldingAccess, HoldingSlot, PendPool, RecordCursor, RecordDiscovery, RootSupply,
            },
            room,
            sign::{SignPermit, SignRights, Tick, TickGrants, TickOwner},
            unit::End,
        },
        cross::{
            admission,
            continuation::ending,
            custody::internal::Binding,
            founding::create_user_local,
            holding::CageSource,
            occupancy::{entry, leave},
        },
        units::{
            communication::sign::SignProvider,
            request::{DispatchError, Grant, ReceiptRights, RouteSlot, RouteTarget},
        },
    },
    metal::processor::treaty::user::Image,
};

use super::{
    BOOT_INPUT, BOOT_OUTPUT, Fast, OBSERVER_CASES, OBSERVER_STACK, PAGE, ROUTE_CASES, pager_image,
    set_case_table, submit_entry, write,
};

#[inline(never)]
pub(in super::super) fn check(
    execution: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    route_records: &'static PendPool<Grant>,
    sign_records: &'static PendPool<SignPermit>,
) {
    static ISSUER: CageStorage = CageStorage::new();
    static CALLER: CageStorage = CageStorage::new();
    static OBSERVER: CageStorage = CageStorage::new();
    static ROUTE: RouteSlot = RouteSlot::new();
    static SOURCE: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
    static CONTROL: HoldingSlot<SignPermit> = HoldingSlot::new();
    static LISTEN: HoldingSlot<SignPermit> = HoldingSlot::new();
    static mut TICK: MaybeUninit<Tick<1>> = MaybeUninit::uninit();
    static mut INDEX: TickGrants<2> = TickGrants::new();
    static mut PROVIDER: MaybeUninit<SignProvider<1>> = MaybeUninit::uninit();

    let issuer = ISSUER.create().unwrap();
    let caller = CALLER.create().unwrap();
    let observer = OBSERVER.create().unwrap();
    let supply = unsafe { Tick::with_grants(&mut *(&raw mut TICK), &mut *(&raw mut INDEX)) };
    let tick = supply.source();
    let source = supply
        .create_tick(
            issuer.directory(),
            &SOURCE,
            SignRights::ALL,
            RootSupply::new(sign_records, &CONTROL),
            Fast,
        )
        .unwrap();
    let (listener, revoke) = tick
        .derive_permit(
            source.holding,
            sign_records,
            &LISTEN,
            SignRights::LISTEN,
            Fast,
        )
        .unwrap();
    let receive_listener = caller.reserve().unwrap();
    let listen = tick
        .transfer_permit_to_cage(listener, &caller, receive_listener, Fast)
        .unwrap();
    caller.receipts().forget(receive_listener).unwrap();

    let image = Image {
        entry: submit_entry(),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let (units, room, dispatchers) = (&execution.units, &execution.room, &execution.dispatchers);
    let requestor = unsafe {
        create_user_local(
            units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            caller.reference(),
        )
    }
    .unwrap();
    let watcher = unsafe {
        create_user_local(
            units,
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
    let provider =
        unsafe { (&mut *(&raw mut PROVIDER)).write(SignProvider::new(units, tick).unwrap()) };
    let receive = caller.reserve_initial(2).unwrap();
    let watch = observer.reserve_initial(1).unwrap();
    let (route, _) = provider
        .routes()
        .open_with_observer(
            &issuer,
            &ROUTE,
            route_records,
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
                rights: ReceiptRights::FULL,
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
    let watch = observer
        .expose_handle(observer_slots.as_slice()[0])
        .unwrap()
        .word();
    let listen_word = caller.expose_handle(listen).unwrap().word();
    const DONE: u64 = 4 << 16;
    const FORGOTTEN: u64 = 6 << 16;

    set_case_table(
        ROUTE_CASES,
        &[
            [REQUEST, request, 1, 4, listen_word, 0, 0, DONE, 1, 0],
            [REQUEST, request, 1, 4, 0, 0, 0, 8, 0, 0],
            [RECALL, receipt, 1, 0, 0, 0, 0, DONE, 1, 0],
            [FORGET, receipt, 1, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            [REQUEST, request, 2, 4, listen_word, 0, 0, DONE, 1, 0],
            [RECALL, receipt, 2, 0, 0, 0, 0, DONE, 1, 0],
            [FORGET, receipt, 2, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            // Withdrawal before Arm rejects admission. After Arm it cancels the wait.
            [REQUEST, request, 3, 4, listen_word, 0, 0, 13, 0, 0],
            [RECALL, receipt, 3, 0, 0, 0, 0, 3 << 16, 8, 0],
            [FORGET, receipt, 3, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            [REQUEST, request, 4, 4, listen_word, 0, 0, 13, 0, 0],
            [RECALL, receipt, 4, 0, 0, 0, 0, DONE, 4, 3],
            [FORGET, receipt, 4, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            // Exhaust Tick registrations after allocating the private Tock.
            [REQUEST, request, 5, 4, listen_word, 0, 0, 3 << 16, 4, 0],
            [RECALL, receipt, 5, 0, 0, 0, 0, 3 << 16, 4, 0],
            [FORGET, receipt, 5, 0, 0, 0, 0, FORGOTTEN, 0, 0],
            [REQUEST, request, 6, 4, listen_word, 0, 0, DONE, 4, 1],
            [RECALL, receipt, 6, 0, 0, 0, 0, DONE, 4, 1],
            [FORGET, receipt, 6, 0, 0, 0, 0, FORGOTTEN, 0, 0],
        ],
        OBSERVER_CASES,
    );
    set_case_table(
        OBSERVER_CASES,
        &[
            [RECALL, watch, 1, 1, 0, 0, 0, 13, 0, 0],
            [RECALL, watch, 1, 0, 0, 0, 0, 2 << 16, 0, 0],
            [FORGET, watch, 1, 0, 0, 0, 0, 5, 0, 0],
            [
                RECALL | (1 << 32),
                watch,
                1,
                1,
                BOOT_OUTPUT,
                16,
                0,
                DONE,
                16,
                0,
            ],
        ],
        BOOT_INPUT,
    );

    let enter = || entry::enter(units, room, dispatchers, execution.terminal);
    let depart = |unit| {
        let occupied = enter().unwrap().unwrap();
        assert_eq!(occupied.unit(), unit);
        leave::vacate(units, room, dispatchers, occupied).unwrap();
        occupied
    };
    let accept = || provider.admit_call(&route, room, dispatchers);
    let recover = || provider.recover_call(&route, room, dispatchers);
    admission::submit(units, room, requestor).unwrap();
    let original = enter().unwrap().unwrap();
    assert_eq!(original.unit(), requestor);
    // The Call Park already exists. Its first observation may arm now.
    assert_eq!(accept(), Ok(true));
    assert_eq!(accept(), Ok(false));
    assert_eq!(recover(), Ok(false));
    assert_eq!(
        provider.routes().withdraw_call(&route, room, original),
        Err(DispatchError::Room(room::Error::Busy))
    );
    leave::vacate(units, room, dispatchers, original).unwrap();
    assert_eq!(accept(), Ok(false));
    admission::submit(units, room, watcher).unwrap();
    let waiter = depart(watcher);
    assert_ne!(waiter, original);
    // A withdrawn observer may park again on the same admitted request.
    provider
        .routes()
        .withdraw_call(&route, room, waiter)
        .unwrap();
    assert_eq!(recover(), Ok(false));
    admission::submit(units, room, watcher).unwrap();
    let resumed = depart(watcher);
    assert_ne!(resumed, waiter);
    assert_eq!(
        provider.routes().withdraw_call(&route, room, waiter),
        Err(DispatchError::Room(room::Error::Gone))
    );
    assert_eq!(recover(), Ok(false));
    assert_eq!(enter(), Ok(None));

    tick.raise_with_permit(source.holding, Fast).unwrap();
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    let immediate = enter().unwrap().unwrap();
    assert_eq!(immediate.unit(), requestor);
    assert_ne!(immediate, original);
    // A saved decision is not permission to resume a still-occupied Unit.
    assert_eq!(accept(), Ok(true));
    assert!(tick.lower_with_permit(source.holding, Fast).unwrap());
    assert_eq!(recover(), Err(DispatchError::Room(room::Error::Busy)));
    assert_eq!(accept(), Ok(false));
    leave::vacate(units, room, dispatchers, immediate).unwrap();
    depart(watcher);
    ending::finish_end(units, room, watcher).unwrap();
    assert_eq!(units.reap(watcher), Ok(End::Returned { value: 0x759 }));

    // Lower did not erase the decision captured before departure.
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));

    let early = depart(requestor);
    provider
        .routes()
        .withdraw_call(&route, room, early)
        .unwrap();
    assert_eq!(accept(), Ok(true));
    assert_eq!(accept(), Ok(false));
    assert_eq!(recover(), Ok(false));
    admission::submit(units, room, requestor).unwrap();

    let armed = depart(requestor);
    assert_ne!(armed, early);
    assert_eq!(accept(), Ok(true));
    assert_eq!(recover(), Ok(false));
    provider
        .routes()
        .withdraw_call(&route, room, armed)
        .unwrap();
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    admission::submit(units, room, requestor).unwrap();
    let rejected = depart(requestor);
    assert_ne!(rejected, armed);
    provider.with_full_tick(|| assert_eq!(accept(), Ok(true)));
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    // The same one-slot Tock and Tick must both be reusable.
    let last = depart(requestor);
    assert_ne!(last, rejected);
    assert_ne!(last, armed);
    assert_eq!(accept(), Ok(true));
    // Neither closing admission nor revoking the Route branch ends an
    // admitted wait. Only revoking LISTEN selects this cancellation.
    route.shut(Fast).unwrap();
    assert_eq!(accept(), Ok(false));
    assert_eq!(recover(), Ok(false));
    route.route_revoker.revoke().unwrap();
    assert_eq!(recover(), Ok(false));
    revoke.revoke().unwrap();
    assert_eq!(recover(), Ok(true));
    assert_eq!(recover(), Ok(false));
    depart(requestor);
    ending::finish_end(units, room, requestor).unwrap();
    assert_eq!(units.reap(requestor), Ok(End::Returned { value: 0x759 }));

    CageSource::from_owner(&caller)
        .release(listen, Fast)
        .unwrap();
    source.holding.release().unwrap();
    source.object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| source.object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = SOURCE.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    for _ in 0..4 {
        tick.collect_grants(source.id, 2).unwrap();
    }
    custody.retire().unwrap();
    let RecordDiscovery::Found(child) = sign_records
        .discover_child(&mut RecordCursor::default(), 8)
        .unwrap()
    else {
        panic!("missing Tick LISTEN child")
    };
    assert_eq!(child.pend_id(), revoke.pend_id());
    child.reclaim(Fast).unwrap();
    let RecordDiscovery::Found(root) = source
        .object
        .discover_root(sign_records, &mut RecordCursor::default(), 8)
        .unwrap()
    else {
        panic!("missing Tick root")
    };
    assert_eq!(root.pend_id(), source.revoker.pend_id());
    root.reclaim(Fast).unwrap();
    returned.retire(Fast).unwrap();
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
        let RecordDiscovery::Found(root) =
            route.discover_root(route_records, &mut cursor, 64).unwrap()
        else {
            panic!("missing Sign Route root")
        };
        root.reclaim(Fast).unwrap();
    }
    route.retire(Fast).unwrap();
    for cage in [&caller, &observer, &issuer] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS routed Sign Wait: Admitted Tock recovered after worker return, independent Recall Park, withdrawal and revoked source\n",
    );
}
