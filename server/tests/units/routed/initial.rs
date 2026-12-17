//! An exact Open request founds two products in a receiving User's Cage.
//! Both parties exercise the actual wire handles, including after ForgetReceive.
use super::{
    Fast,
    delivery::{close, depart_local, finish, issue, local, open, retire_role, retire_route},
    script::Script,
    write,
};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{CageOwner, CageStorage},
        nest::DeckPermit,
        pend::{
            HoldingAccess,
            role::{Class, Issuer, Limit},
        },
    },
    cross::{admission, custody::internal::Binding},
    units::{
        delivery::{Domain, Opening, Provider, Roles},
        request::RouteSlot,
    },
};
use limen_treaty::units::delivery::{CAGE, OPEN};

#[inline(never)]
pub(super) fn check(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
) {
    static USERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static HOMES: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static ROUTES: CageStorage = CageStorage::new();
    static SLOTS: [RouteSlot; 3] = [const { RouteSlot::new() }; 3];
    static mut DIRECTORY: MaybeUninit<CageOwner> = MaybeUninit::uninit();
    static mut ROLES: [MaybeUninit<Issuer>; 5] = [const { MaybeUninit::uninit() }; 5];
    static mut SERVICE: MaybeUninit<Provider<1, 1, 1>> = MaybeUninit::uninit();

    let (units, room, set) = (&exec.units, &exec.room, &exec.dispatchers);
    let users = USERS.each_ref().map(|s| s.create().unwrap());
    let [receiver, sender] = &users;
    let [home, opening] = HOMES.each_ref().map(|s| s.create().unwrap());
    // This peer invokes the fixture once, retaining the directory and service
    // for the whole run. Every original root is returned before Pool teardown.
    let directory = unsafe { &*(&mut *(&raw mut DIRECTORY)).write(ROUTES.create().unwrap()) };
    let slots = unsafe { &mut *(&raw mut ROLES) };
    let mut slots = slots.iter_mut();
    let mut issue = |source: &CageOwner, holder: &CageOwner, class| {
        let limit = Limit::new(class, 0).unwrap();
        let issuer = &*slots.next().unwrap().write(Issuer::new(limit));
        let (target, word, _) = issue((issuer, limit), source, holder, supplies);
        (issuer, target, word.word())
    };
    let (r, receive, receive_word) = issue(&home, receiver, Class::RECEIVE);
    let (b, branch, branch_word) = issue(&home, receiver, Class::BRANCH);
    let (d, deliver, deliver_word) = issue(&home, sender, Class::DELIVER);
    let (p, provision, provision_word) = issue(&opening, sender, Class::new(0x1000, 1).unwrap());
    let (t, target, target_word) = issue(&opening, sender, Class::new(0x1000, 2).unwrap());

    // Six simultaneous holdings on the receiving side, five on the sending side.
    let original = supplies.segments.capacity().unwrap();
    let callers = [0usize, 1].map(|i| {
        users[i].supply(supplies.segments, Fast).unwrap();
        local(exec, i, binding, permit, &users[i])
    });
    let provider = Provider::new(
        units,
        receiver,
        Roles {
            receive,
            branch,
            deliver,
        },
        None,
        None,
        Some(Opening {
            domain: Domain::Cage,
            provision,
            target,
            unit: callers[0],
            issuer: directory,
            slot: &SLOTS[2],
            records: supplies.routes,
        }),
    )
    .unwrap();
    let service = unsafe { &*(&mut *(&raw mut SERVICE)).write(provider) };
    let routes = [0usize, 1].map(|i| {
        open(
            service,
            Domain::Cage,
            callers[i],
            &users[i],
            directory,
            &SLOTS[i],
            supplies,
        )
    });

    let [ordinal, namespace] = routes[1].0.id().words();
    let identity = [ordinal + 1, namespace];
    // Only the sender's second request is named by this Initial reservation.
    let mut read = Script::new(0, routes[0].1, routes[0].2);
    let initial = [
        1,
        0,
        receive_word,
        branch_word,
        2,
        ordinal,
        namespace,
        CAGE,
        1 << 16,
        OPEN,
        2,
        0,
        2,
        2,
        0,
        3,
        0x1000,
        4,
        0,
        2,
        1,
        3,
        0x1000,
        11,
        0,
    ];
    read.call(&initial, &[1]);
    read.call(&[6, 0, receive_word, 1], &[1, 0]);
    // This new Cage exported the two local roles and the original Route pair
    // in order. No other publication can intervene before the two new words.
    let request = routes[0].2 + 1;
    let receipt = request + 1;
    read.call(&[6, 0, receive_word, 1], &[2, 24, 2, request, receipt]);
    read.call(&[7, 0, receive_word, 1], &[]);
    read.identify(request, receipt, identity);
    assert_eq!(read.finish(), 4);

    let mut send = Script::new(1, routes[1].1, routes[1].2);
    let open = [OPEN, 0, provision_word, target_word, 1, deliver_word, 1];
    send.reject(&open, 2);
    send.replay(&open, &identity);
    assert_eq!(send.finish(), 2);

    let depart = |i: usize| depart_local(exec, callers[i]);
    let serve = |i: usize| {
        assert_eq!(
            service.service_call(Domain::Cage, &routes[i].0, room, set),
            Ok(true)
        );
        depart(i);
    };
    for (i, unit) in callers.iter().enumerate() {
        admission::submit(units, room, *unit).unwrap();
        depart(i);
        serve(i);
    }
    assert!(service.take_opened().unwrap().is_none());
    serve(0); // Inspect sees Pending after the rejected Open.
    serve(1); // The exact request, replay and Recall all name one publication.
    let opened = service.take_opened().unwrap().unwrap();
    assert_eq!(opened.id().words(), identity);
    assert!(service.take_opened().unwrap().is_none());
    serve(0); // Inspect the two words.
    serve(0); // Forget the receiving result, then Identify the actual Route pair.
    for unit in callers {
        finish(exec, unit);
    }
    close(receiver);
    close(sender);
    assert_eq!(supplies.segments.capacity().unwrap(), original);
    for (route, ..) in routes {
        retire_route(route, supplies);
    }
    retire_route(opened, supplies);
    close(directory);
    close(&home);
    close(&opening);
    for issuer in [r, b, d, p, t] {
        retire_role(issuer, supplies);
    }
    write(
        "PASS routed Initial: exact Open, rejected prefix, replay, paired Identify after Forget and original refund\n",
    );
}
