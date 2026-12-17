//! Separate User Cages control a real RTC lease and observe its history.
use core::mem::MaybeUninit;

use limen_treaty::control::{FORGET, RECALL, REQUEST};
use {
    limen_server::{
        basis::{
            cage::{CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
            pend::role::{Issuer, Limit},
            pend::{HoldingSlot, RecordCursor, RecordDiscovery, RootSupply},
            sign::{SignPermit, SignRights, Tick, TickGrants, TickOwner},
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
            communication::interrupt::{InterruptProvider, InterruptSource, Progress},
            request::{ReceiptRights, RouteSlot, RouteTarget},
        },
    },
    metal::processor::treaty::user::Image,
};

use super::{
    BOOT_INPUT, Fast, PAGE, ROUTE_CASES, pager_image, set_case_table, submit_entry, write,
};

use super::{OBSERVER_CASES, OBSERVER_STACK};
use limen_server::units::communication::{
    interrupt::{BindingId, ProgrammingId},
    sign::SignProvider,
};
pub(in super::super) enum Action {
    Attach(BindingId),
    Enable(ProgrammingId),
    Notify(BindingId),
    Recheck,
    Isolate(BindingId),
}
type Provider = InterruptProvider<1>;
type Source = InterruptSource<1>;

#[inline(never)]
pub(in super::super) fn check(
    execution: &'static guest::execution::Resident,
    input: &super::super::shared::Peer,
    controller: metal::model::PhysicalAddress,
    number: u32,
    mut native: impl FnMut(&'static Source, Action),
) {
    let super::super::ServiceSupplies {
        routes: route_records,
        signs: sign_records,
        roles,
        ..
    } = input.service_supplies;
    let (binding, permit) = (input.binding, input.permit);
    static mut IRQ: MaybeUninit<Source> = MaybeUninit::uninit();
    static mut MANAGER: MaybeUninit<Issuer> = MaybeUninit::uninit();
    static mut VIEW: MaybeUninit<Issuer> = MaybeUninit::uninit();
    static ISSUER: CageStorage = CageStorage::new();
    static OBSERVER: CageStorage = CageStorage::new();
    let observer = OBSERVER.create().unwrap();
    static CALLER: CageStorage = CageStorage::new();

    static ROUTE: RouteSlot = RouteSlot::new();
    static SOURCE: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
    static CONTROL: HoldingSlot<SignPermit> = HoldingSlot::new();
    static SEND: HoldingSlot<SignPermit> = HoldingSlot::new();
    static mut TICK: MaybeUninit<Tick<1>> = MaybeUninit::uninit();
    static mut INDEX: TickGrants<4> = TickGrants::new();
    static mut PROVIDER: MaybeUninit<Provider> = MaybeUninit::uninit();

    let issuer = ISSUER.create().unwrap();
    static ROLE_HOME: CageStorage = CageStorage::new();
    let home = ROLE_HOME.create().unwrap();
    let caller = CALLER.create().unwrap();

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
    let (sender, revoke) = tick
        .derive_permit(source.holding, sign_records, &SEND, SignRights::RAISE, Fast)
        .unwrap();
    let receive_sender = caller.reserve().unwrap();
    let raise = tick
        .transfer_permit_to_cage(sender, &caller, receive_sender, Fast)
        .unwrap();
    caller.receipts().forget(receive_sender).unwrap();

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

    let publish = |caller: &limen_server::basis::cage::CageOwner,
                   storage: &'static mut MaybeUninit<Issuer>,
                   class| {
        let limit = Limit::new(class, 0).unwrap();
        let role = &*storage.write(Issuer::new(limit));
        let position = caller.reserve_initial(1).unwrap();
        let (target, _) = role
            .publish(home.directory(), roles, caller, position, limit, Fast)
            .unwrap();
        let handle = caller
            .receipts()
            .initial_result(position)
            .unwrap()
            .unwrap()
            .as_slice()[0];
        caller.receipts().forget(position).unwrap();
        (role, target, handle)
    };
    let (manager, target, control) = publish(
        &caller,
        unsafe { &mut *(&raw mut MANAGER) },
        Source::class(),
    );
    let (viewer, observation, view) = publish(
        &observer,
        unsafe { &mut *(&raw mut VIEW) },
        Provider::observation_class(),
    );

    let irq = unsafe { &*(&mut *(&raw mut IRQ)).write(Source::new(controller, number, target)) };
    let provider = Provider::new(units, irq, tick, observation).unwrap();
    let provider = unsafe { &*(&mut *(&raw mut PROVIDER)).write(provider) };
    let receive = caller.reserve_initial(2).unwrap();
    let route = provider
        .routes()
        .open(
            &issuer,
            &ROUTE,
            route_records,
            RouteTarget {
                unit: requestor,
                cage: &caller,
                receive,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let handles = caller.receipts().initial_result(receive).unwrap().unwrap();
    caller.receipts().forget(receive).unwrap();
    let expose = |handle| caller.expose_handle(handle).unwrap().word();
    let request = expose(handles.as_slice()[0]);
    let receipt = expose(handles.as_slice()[1]);
    let ctl = expose(control);

    let scope = route.id().words()[1];
    let first = 1u64 << 32;
    let program = first + 1;
    let words = unsafe {
        super::route_words()
            .cast::<u8>()
            .add((BOOT_INPUT - ROUTE_CASES) as usize)
            .cast::<[u64; 6]>()
    };
    // No User is running while this original read-only case page is written.
    unsafe { words.write([3, 0, ctl, first, scope, 0]) }
    const DONE: u64 = 4 << 16;
    let forget = |seq| [FORGET, receipt, seq, 0, 0, 0, 0, 6 << 16, 0, 0];
    set_case_table(
        ROUTE_CASES,
        &[
            [
                REQUEST,
                request,
                1,
                1,
                ctl,
                expose(raise),
                0,
                DONE,
                first,
                scope,
            ],
            forget(1),
            // No output buffer. Recall must recover the same program identity.
            [
                REQUEST | (1 << 32),
                request,
                2,
                BOOT_INPUT,
                48,
                0,
                0,
                DONE | 11,
                16,
                0,
            ],
            [RECALL, receipt, 2, 0, 0, 0, 0, DONE, program, scope],
            forget(2),
            [REQUEST, request, 3, 2, ctl, first, scope, 13, 0, 0],
            [RECALL, receipt, 3, 0, 0, 0, 0, DONE, 0, 0],
            forget(3),
        ],
        BOOT_INPUT,
    );
    let depart = || {
        let occupied = entry::enter(units, room, dispatchers, execution.terminal)
            .unwrap()
            .unwrap();
        assert_eq!(occupied.unit(), requestor);
        leave::vacate(units, room, dispatchers, occupied).unwrap();
        occupied
    };
    admission::submit(units, room, requestor).unwrap();
    depart();
    assert_eq!(provider.commit_call(&route, room, dispatchers), Ok(true));
    assert_eq!(provider.commit_call(&route, room, dispatchers), Ok(false));
    assert_eq!(
        provider.routes().deliver_call(&route, room, dispatchers),
        Ok(true)
    );
    assert_eq!(
        provider.routes().deliver_call(&route, room, dispatchers),
        Ok(false)
    );
    let id = provider.binding([first, scope]).unwrap();
    native(irq, Action::Attach(id));
    depart();
    assert_eq!(provider.commit_call(&route, room, dispatchers), Ok(true));
    let issued = provider.programming([program, scope]).unwrap();
    assert_eq!(irq.inspect_programming(issued), Ok(Progress::Recorded));
    static DRIVER: CageStorage = CageStorage::new();
    static SIGN_HOME: CageStorage = CageStorage::new();
    static WAIT: RouteSlot = RouteSlot::new();
    static LISTEN: HoldingSlot<SignPermit> = HoldingSlot::new();
    static mut SIGN: MaybeUninit<SignProvider<1>> = MaybeUninit::uninit();
    let driver = DRIVER.create().unwrap();
    let sign_home = SIGN_HOME.create().unwrap();
    let (listener, driver_branch) = tick
        .derive_permit(
            source.holding,
            sign_records,
            &LISTEN,
            SignRights::LISTEN,
            Fast,
        )
        .unwrap();
    let position = driver.reserve().unwrap();
    let listen = tick
        .transfer_permit_to_cage(listener, &driver, position, Fast)
        .unwrap();
    driver.receipts().forget(position).unwrap();
    let sleeper = unsafe {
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
            driver.reference(),
        )
    }
    .unwrap();
    let sign = unsafe { &*(&mut *(&raw mut SIGN)).write(SignProvider::new(units, tick).unwrap()) };
    let receive = driver.reserve_initial(2).unwrap();
    let wait = sign
        .routes()
        .open(
            &sign_home,
            &WAIT,
            route_records,
            RouteTarget {
                unit: sleeper,
                cage: &driver,
                receive,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let grants = driver.receipts().initial_result(receive).unwrap().unwrap();
    driver.receipts().forget(receive).unwrap();
    let word = |h| driver.expose_handle(h).unwrap().word();
    set_case_table(
        OBSERVER_CASES,
        &[
            [
                REQUEST,
                word(grants.as_slice()[0]),
                1,
                4,
                word(listen),
                0,
                0,
                DONE,
                1,
                0,
            ],
            [
                FORGET,
                word(grants.as_slice()[1]),
                1,
                0,
                0,
                0,
                0,
                6 << 16,
                0,
                0,
            ],
        ],
        BOOT_INPUT,
    );
    let drive = || {
        let occupied = entry::enter(units, room, dispatchers, execution.terminal)
            .unwrap()
            .unwrap();
        assert_eq!(occupied.unit(), sleeper);
        leave::vacate(units, room, dispatchers, occupied).unwrap();
    };
    admission::submit(units, room, sleeper).unwrap();
    drive();
    assert_eq!(sign.admit_call(&wait, room, dispatchers), Ok(true));
    assert_eq!(sign.recover_call(&wait, room, dispatchers), Ok(false));
    native(irq, Action::Enable(issued));
    native(irq, Action::Notify(id));
    assert_eq!(sign.recover_call(&wait, room, dispatchers), Ok(true));
    drive();
    ending::finish_end(units, room, sleeper).unwrap();
    assert_eq!(units.reap(sleeper), Ok(End::Returned { value: 0x759 }));
    assert!(
        tick.lower_with_permit((CageSource::from_owner(&driver), listen), Fast)
            .is_err()
    );
    assert!(tick.lower_with_permit(source.holding, Fast).unwrap());
    native(irq, Action::Recheck);
    for handle in [listen]
        .into_iter()
        .chain(grants.as_slice().iter().copied())
    {
        CageSource::from_owner(&driver)
            .release(handle, Fast)
            .unwrap();
    }
    write("PASS RTC -> routed LISTEN Wait -> authorized Lower -> device recheck\n");
    assert_eq!(
        provider.routes().deliver_call(&route, room, dispatchers),
        Ok(true)
    );
    // Withdraw the original Unbind return before commitment. The
    // binding must still close once, and Recall must retain its decision.
    let unbind = depart();
    provider
        .routes()
        .withdraw_call(&route, room, unbind)
        .unwrap();
    assert_eq!(provider.commit_call(&route, room, dispatchers), Ok(true));
    assert_eq!(provider.commit_call(&route, room, dispatchers), Ok(false));
    assert_eq!(
        provider.routes().deliver_call(&route, room, dispatchers),
        Ok(false)
    );
    admission::submit(units, room, requestor).unwrap();
    native(irq, Action::Isolate(id));
    irq.finalize(id, Fast).unwrap();
    depart();
    ending::finish_end(units, room, requestor).unwrap();
    assert_eq!(units.reap(requestor), Ok(End::Returned { value: 0x759 }));
    unsafe {
        words
            .cast::<[u64; 2]>()
            .write(limen_treaty::routing::InspectRoute::INPUT)
    }

    let release = CageSource::from_owner(&caller);
    for handle in [control, raise]
        .into_iter()
        .chain(handles.as_slice().iter().copied())
    {
        release.release(handle, Fast).unwrap();
    }
    source.holding.release().unwrap();
    tick.collect_grants(source.id, 4).unwrap();
    source.object.revoke(Fast).unwrap();
    assert!((0..128).any(|_| source.object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = SOURCE.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    for _ in 0..4 {
        tick.collect_grants(source.id, 4).unwrap();
    }
    custody.retire().unwrap();
    let mut children = [Some(revoke.pend_id()), Some(driver_branch.pend_id())];
    let mut cursor = RecordCursor::default();
    for _ in 0..2 {
        let RecordDiscovery::Found(child) = sign_records.discover_child(&mut cursor, 64).unwrap()
        else {
            panic!("missing Tick child")
        };
        let found = children
            .iter_mut()
            .find(|entry| **entry == Some(child.pend_id()))
            .unwrap();
        *found = None;
        child.reclaim(Fast).unwrap();
    }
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
    let retire = |route: &limen_server::units::request::RouteAccess| {
        route.revoke(Fast).unwrap();
        assert!((0..16).any(|_| route.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        for _ in 0..2 {
            let RecordDiscovery::Found(root) =
                route.discover_root(route_records, &mut cursor, 64).unwrap()
            else {
                panic!("missing Interrupt Route root")
            };
            root.reclaim(Fast).unwrap();
        }
        route.retire(Fast).unwrap();
    };
    retire(&route);
    retire(&wait);
    let watcher = unsafe {
        create_user_local(
            units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            observer.reference(),
        )
    }
    .unwrap();
    let position = observer.reserve_initial(2).unwrap();
    let watch = provider
        .routes()
        .open(
            &issuer,
            &ROUTE,
            route_records,
            RouteTarget {
                unit: watcher,
                cage: &observer,
                receive: position,
                rights: ReceiptRights::FULL,
            },
            Fast,
        )
        .unwrap();
    let entries = observer
        .receipts()
        .initial_result(position)
        .unwrap()
        .unwrap();
    observer.receipts().forget(position).unwrap();
    let request = observer
        .expose_handle(entries.as_slice()[0])
        .unwrap()
        .word();
    let receipt = observer
        .expose_handle(entries.as_slice()[1])
        .unwrap()
        .word();
    let obs = observer.expose_handle(view).unwrap().word();
    let forget = |seq| [FORGET, receipt, seq, 0, 0, 0, 0, 6 << 16, 0, 0];
    set_case_table(
        ROUTE_CASES,
        &[
            [REQUEST, request, 1, 4, obs, first, scope, DONE, 3, 0],
            forget(1),
            [REQUEST, request, 2, 5, obs, program, scope, DONE, 4, 0],
            forget(2),
        ],
        BOOT_INPUT,
    );
    admission::submit(units, room, watcher).unwrap();
    for i in 0..3 {
        let occupied = entry::enter(units, room, dispatchers, execution.terminal)
            .unwrap()
            .unwrap();
        assert_eq!(occupied.unit(), watcher);
        leave::vacate(units, room, dispatchers, occupied).unwrap();
        if i < 2 {
            assert_eq!(provider.service_call(&watch, room, dispatchers), Ok(true))
        }
    }
    ending::finish_end(units, room, watcher).unwrap();
    assert_eq!(units.reap(watcher), Ok(End::Returned { value: 0x759 }));
    irq.forget_retired(id).unwrap();
    for handle in [view].into_iter().chain(entries.as_slice().iter().copied()) {
        CageSource::from_owner(&observer)
            .release(handle, Fast)
            .unwrap();
    }
    retire(&watch);
    for (role, target) in [(manager, irq.control()), (viewer, provider.observation())] {
        target.revoke(Fast).unwrap();
        assert!((0..64).any(|_| target.advance(Fast).unwrap() == ObjectProgress::Detached));
        let returned = role.returned().unwrap().unwrap();
        returned.take().unwrap();
        let RecordDiscovery::Found(root) = target
            .discover_root(roles, &mut RecordCursor::default(), 64)
            .unwrap()
        else {
            panic!("missing role root")
        };
        root.reclaim(Fast).unwrap();
        returned.retire(Fast).unwrap();
    }

    for cage in [&caller, &observer, &issuer, &home, &driver, &sign_home] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }

    write(
        "PASS routed Interrupt 2.0: Bind InspectBinding Rearm Recall InspectProgramming Unbind retired history\n",
    );
}
