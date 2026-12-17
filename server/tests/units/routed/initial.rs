//! An exact Open request founds two products in a receiving User's Cage.
//! Both parties exercise the actual wire handles, including after ForgetReceive.
use super::{
    Fast,
    delivery::{caller, close, depart, finish, issue, open, retire_role, retire_route},
    race::{self, Competitor, Order},
    script::Script,
    write,
};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{self, CageOwner, CageStorage},
        nest::DeckPermit,
        pend::{
            HoldingAccess,
            role::{Class, Issuer, Limit},
        },
    },
    cross::{
        admission,
        custody::internal::Binding,
        holding::{CageSource, SourceError},
    },
    units::{
        delivery::{Domain, Opening, Provider, Roles},
        request::RouteSlot,
    },
};
use limen_treaty::{
    model::Handle,
    units::delivery::{CAGE, OPEN},
};

#[inline(never)]
pub(in super::super) fn check(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
) {
    const COUNT: usize = 1 + race::TRIALS.len();
    static mut ROLES: [MaybeUninit<Issuer>; 5] = [const { MaybeUninit::uninit() }; 5];
    static mut SERVICES: [MaybeUninit<Provider<1, 1, 1>>; COUNT] =
        [const { MaybeUninit::uninit() }; COUNT];
    static mut DIRECTORIES: [MaybeUninit<CageOwner>; COUNT] =
        [const { MaybeUninit::uninit() }; COUNT];

    // This peer runs the fixture once. Each service retains its own directory
    // reference. Reuse only the backing slots after their roots have returned.
    let mut issuers = unsafe { &mut *(&raw mut ROLES) }.iter_mut();
    let roles = [
        Class::RECEIVE,
        Class::BRANCH,
        Class::DELIVER,
        Class::new(0x1000, 1).unwrap(),
        Class::new(0x1000, 2).unwrap(),
    ]
    .map(|class| {
        let limit = Limit::new(class, 0).unwrap();
        (&*issuers.next().unwrap().write(Issuer::new(limit)), limit)
    });
    let services = unsafe { &mut *(&raw mut SERVICES) };
    let directories = unsafe { &mut *(&raw mut DIRECTORIES) };
    let trials = core::iter::once(None).chain(race::TRIALS.into_iter().map(Some));
    for ((service, directory), trial) in services.iter_mut().zip(directories).zip(trials) {
        run(
            exec, binding, permit, supplies, roles, service, directory, trial,
        );
    }
    write(
        "PASS routed Initial: exact Open, rejected prefix, replay, paired Identify after Forget, cross-Deck races and original refund\n",
    );
}

#[inline(never)]
fn run(
    exec: &'static guest::execution::Resident,
    binding: Binding,
    permit: HoldingAccess<DeckPermit>,
    supplies: super::super::ServiceSupplies,
    roles: [(&'static Issuer, Limit); 5],
    storage: &'static mut MaybeUninit<Provider<1, 1, 1>>,
    directory: &'static mut MaybeUninit<CageOwner>,
    trial: Option<(Competitor, Order)>,
) {
    static USERS: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static HOMES: [CageStorage; 2] = [const { CageStorage::new() }; 2];
    static ROUTES: CageStorage = CageStorage::new();
    static SLOTS: [RouteSlot; 3] = [const { RouteSlot::new() }; 3];

    let (units, room, set) = (&exec.units, &exec.room, &exec.dispatchers);
    let users = USERS.each_ref().map(|s| s.create().unwrap());
    let [receiver, sender] = &users;
    let [home, opening] = HOMES.each_ref().map(|s| s.create().unwrap());
    let directory = &*directory.write(ROUTES.create().unwrap());
    let (receive, r, _) = issue(roles[0], &home, receiver, supplies);
    let (branch, b, _) = issue(roles[1], &home, receiver, supplies);
    let (deliver, d, revoke) = issue(roles[2], &home, sender, supplies);
    let (provision, p, _) = issue(roles[3], &opening, sender, supplies);
    let (target, t, _) = issue(roles[4], &opening, sender, supplies);

    // Six simultaneous holdings on the receiving side, five on the sending side.
    let original = supplies.segments.capacity().unwrap();
    let callers = [0usize, 1].map(|i| {
        users[i].supply(supplies.segments, Fast).unwrap();
        caller(exec, i, binding, permit, &users[i])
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
    let service = &*storage.write(provider);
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
    // The replay case sends a rejected prefix. A competing Open is always
    // the sender's first request. Both name one exact sequence.
    let sequence = if trial.is_some() { 1 } else { 2 };
    let mut read = Script::new(0, routes[0].1, routes[0].2);
    let initial = [
        1,
        0,
        r.word(),
        b.word(),
        2,
        ordinal,
        namespace,
        CAGE,
        1 << 16,
        OPEN,
        sequence,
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
    let request = routes[0].2 + 1;
    let receipt = request + 1;
    let mut send = Script::new(1, routes[1].1, routes[1].2);
    let open = [OPEN, 0, p.word(), t.word(), 1, d.word(), 1];
    let [(read_route, ..), (send_route, ..)] = routes;
    let pair = [(callers[0], read_route), (callers[1], send_route)];
    let source = CageSource::from_owner(sender);
    let sources = || [p, t].map(|word| source.resolve_wire(word).unwrap());
    let originals = sources();
    let (pair, delivered) = if let Some((other, order)) = trial {
        if other != Competitor::Exit {
            read.outcome(&[3, 0, r.word(), 1]);
        }
        assert_eq!(read.finish(), if other == Competitor::Exit { 1 } else { 2 });
        send.open_outcome(&open, identity);
        assert_eq!(send.finish(), 1);
        race::run(
            exec,
            service,
            pair,
            revoke,
            other,
            order,
            race::Operation::Initial,
        )
    } else {
        read.call(&[6, 0, r.word(), 1], &[1, 0]);
        read.call(&[6, 0, r.word(), 1], &[2, 24, 2, request, receipt]);
        read.call(&[7, 0, r.word(), 1], &[]);
        read.identify(request, receipt, identity);
        assert_eq!(read.finish(), 4);
        send.reject(&open, 2);
        send.replay(&open, &identity);
        assert_eq!(send.finish(), 2);

        let serve = |i: usize| {
            assert_eq!(
                service.service_call(Domain::Cage, &pair[i].1, room, set),
                Ok(true)
            );
            depart(exec, i, callers[i]);
        };
        for (i, unit) in callers.iter().enumerate() {
            admission::submit(units, room, *unit).unwrap();
            depart(exec, i, *unit);
            serve(i);
        }
        assert!(service.take_opened().unwrap().is_none());
        serve(0); // Inspect sees Pending after the rejected Open.
        serve(1); // The exact request, replay and Recall all name one publication.
        serve(0); // Inspect the two words.
        serve(0); // Forget the receiving result, then Identify the actual Route pair.
        for unit in callers {
            finish(exec, unit);
        }
        (pair, true)
    };

    // Open publishes a Route and its two holdings. No delivery history
    // substitutes for that Route, even after both Users have exited.
    let opened = service.take_opened().unwrap();
    assert_eq!(
        opened.as_ref().map(|r| r.id().words()),
        delivered.then_some(identity)
    );
    assert!(service.take_opened().unwrap().is_none());
    assert_eq!(service.advance_history(Domain::Cage), Ok(false));
    assert_eq!(service.advance_receives(), Ok(false));
    assert_eq!(receiver.reference().advance_receive_retirement(), Ok(false));
    assert_eq!(sources(), originals);
    let destination = CageSource::from_owner(receiver);
    let products =
        [request, receipt].map(|word| destination.resolve_wire(Handle::from_word(word).unwrap()));
    if delivered {
        let [route, receipt] = products.map(Result::unwrap);
        assert_ne!(route, receipt);
    } else {
        assert_eq!(
            products,
            [Err(SourceError::Cage(cage::Error::StaleHandle)); 2]
        );
    }
    close(receiver);
    close(sender);
    assert_eq!(supplies.segments.capacity().unwrap(), original);
    for (_, route) in pair {
        retire_route(route, supplies);
    }
    if let Some(opened) = opened {
        retire_route(opened, supplies);
    }
    close(directory);
    close(&home);
    close(&opening);
    for (issuer, _) in roles {
        retire_role(issuer, supplies);
    }
}
