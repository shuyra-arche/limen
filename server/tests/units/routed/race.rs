//! Two fixed-local Users leave real pending Calls on separate Decks. Each
//! trial has fresh authorities and checks both returns against the winner.
use super::{
    super::other_deck,
    delivery::depart,
    script::{DONE, REJECTED, Script},
    write,
};
use limen_server::{
    basis::{
        pend::{self, BranchRevoker},
        unit::{End, UnitId},
    },
    cross::{admission, continuation::ending},
    units::{
        delivery::{Domain, Provider},
        request::RouteAccess,
    },
    utils::sync::treaty::TurnAcquireError,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Competitor {
    Cancel,
    Revoke,
    Exit,
}

#[derive(Clone, Copy)]
pub(super) enum Order {
    Before,
    Concurrent,
    After,
}

pub(super) const TRIALS: [(Competitor, Order); 9] = {
    use Competitor::*;
    use Order::*;
    [
        (Cancel, Before),
        (Cancel, Concurrent),
        (Cancel, After),
        (Revoke, Before),
        (Revoke, Concurrent),
        (Revoke, After),
        (Exit, Before),
        (Exit, Concurrent),
        (Exit, After),
    ]
};

#[derive(Clone, Copy)]
pub(super) enum Operation {
    Grant(&'static str),
    Initial,
    Bytes,
    Payload,
}

/// The last Call remains observable until End. In particular, an exiting
/// receiver reports the Reserve result directly. A transport Forget there
/// would race the sender for the same Cage before the intended User exit.
pub(super) fn reserve(script: &mut Script, request: &[u64], receive: u64, other: Competitor) {
    if other == Competitor::Exit {
        script.outcome(request);
    } else {
        script.call(request, &[1]);
        // A revocation trial runs Cancel afterwards to observe the winner.
        script.outcome(&[3, 0, receive, 1]);
    }
}

type Pair = [(UnitId, RouteAccess); 2];

/// Both callers have left their actual occupancies before the two resident
/// dispatchers compete. Neither caller forgets the final Route or business result.
#[inline(never)]
pub(super) fn run(
    exec: &'static guest::execution::Resident,
    service: &'static Provider<1, 1, 1>,
    [(receiver, receive), (sender, deliver)]: Pair,
    revoke: BranchRevoker,
    other: Competitor,
    order: Order,
    op: Operation,
) -> (Pair, bool) {
    let (domain, name) = match op {
        Operation::Grant(label) => (Domain::Cage, label),
        Operation::Initial => (Domain::Cage, "Initial"),
        Operation::Bytes => (Domain::Copy, "Bytes"),
        Operation::Payload => (Domain::Copy, "Payload"),
    };
    write("routed ");
    write(name);
    write(match other {
        Competitor::Cancel => "/Cancel ",
        Competitor::Revoke => "/Revoke ",
        Competitor::Exit => "/End ",
    });
    write(match order {
        Order::Before => "before ",
        Order::Concurrent => "concurrent ",
        Order::After => "after ",
    });
    let (units, room, set) = (&exec.units, &exec.room, &exec.dispatchers);
    let serve_receiver = || {
        assert_eq!(
            service.service_call(Domain::Cage, &receive, room, set),
            Ok(true)
        )
    };
    admission::submit(units, room, receiver).unwrap();
    depart(exec, 0, receiver);
    serve_receiver();
    // Open checks that the target Unit is still living. Vacating its
    // final occupancy already closes that gate, before finish_end releases
    // the Cage binding. Race the entire departure, including the User exit.
    if other != Competitor::Exit {
        depart(exec, 0, receiver);
    }
    admission::submit(units, room, sender).unwrap();
    depart(exec, 1, sender);
    let mut revoke_busy = false;
    let mut compete = || match other {
        Competitor::Cancel => serve_receiver(),
        Competitor::Exit => {
            depart(exec, 0, receiver);
            ending::finish_end(units, room, receiver).unwrap();
        }
        Competitor::Revoke => match revoke.revoke() {
            Ok(_) => (),
            Err(pend::Error::Acquire(TurnAcquireError::Busy))
                if matches!(order, Order::Concurrent) =>
            {
                revoke_busy = true
            }
            Err(err) => panic!("unexpected revocation {err:?}"),
        },
    };
    // Replay both serial orders as controls. Each case starts from fresh
    // roots and the same real departed calls as the two-hart execution.
    let deliver = match order {
        Order::Concurrent => other_deck::race(service, domain, deliver, compete),
        Order::Before | Order::After => {
            if matches!(order, Order::Before) {
                compete();
            }
            assert_eq!(service.service_call(domain, &deliver, room, set), Ok(true));
            if matches!(order, Order::After) {
                compete();
            }
            deliver
        }
    };
    // In the revocation case, settle the delivery first. A refused fast
    // attempt can now finish after the competing pins have gone.
    let retire = || {
        revoke.revoke().unwrap();
        service.advance_history(domain).unwrap()
    };
    let early = (other == Competitor::Revoke).then(|| {
        let retired = retire();
        serve_receiver();
        retired
    });
    // A fixed-local Unit must resume on its own installed Deck.
    depart(exec, 1, sender);
    ending::finish_end(units, room, sender).unwrap();
    if other != Competitor::Exit {
        depart(exec, 0, receiver);
        ending::finish_end(units, room, receiver).unwrap();
    }
    let refusal = if other == Competitor::Revoke { 2 } else { 3 };
    // Delivery and Cancel discover authorities in shared pools. Either can
    // return Busy before publication. A rejected sequence has no effect.
    // Neither the serial controls nor receiver End races admit this result.
    const BUSY: u64 = 12;
    let (delivered, delivery_busy) = match units.reap(sender).unwrap() {
        End::Returned { value } if value == (DONE | 1) => (true, false),
        End::Returned { value } if value == (REJECTED | refusal) => (false, false),
        End::Returned { value }
            if value == (REJECTED | BUSY)
                && matches!(order, Order::Concurrent)
                && matches!(other, Competitor::Cancel | Competitor::Revoke) =>
        {
            (false, true)
        }
        end => panic!("unexpected delivery result {end:?}"),
    };
    match order {
        Order::Before => assert!(!delivered),
        Order::Concurrent => assert!(!revoke_busy || delivered || delivery_busy),
        Order::After => assert!(delivered),
    }
    let result = match other {
        Competitor::Exit => DONE | 1,
        _ if delivered => DONE | 2,
        _ => DONE | 3,
    };
    let receiver_end = units.reap(receiver).unwrap();
    let cancel_busy = receiver_end
        == End::Returned {
            value: REJECTED | BUSY,
        };
    if cancel_busy {
        assert!(matches!(
            (other, order),
            (Competitor::Cancel, Order::Concurrent)
        ));
        // A refused Cancel cannot make a delivery stale. Either the operation
        // committed, or both calls refused and only exit can drain the slot.
        assert!(delivered || delivery_busy);
    } else {
        assert_eq!(receiver_end, End::Returned { value: result });
    }
    // If End won, the peer's idle step may already have retired the receipt.
    let removed = service.advance_receives().unwrap();
    assert!(removed || (!delivered && other == Competitor::Exit));
    assert_eq!(service.advance_receives(), Ok(false));
    let retired = early.unwrap_or_else(|| {
        assert_eq!(service.advance_history(domain), Ok(false));
        retire()
    });
    // Open publishes the new Route itself, not a Copy or Grant history.
    assert_eq!(retired, delivered && !matches!(op, Operation::Initial));
    assert_eq!(service.advance_history(domain), Ok(false));
    write(if delivered {
        "delivered=1"
    } else {
        "delivered=0"
    });
    if delivery_busy {
        write(" busy=1");
    }
    if cancel_busy {
        write(" cancel_busy=1");
    }
    if revoke_busy {
        write(" revoke_busy=1");
    }
    write("\n");
    ([(receiver, receive), (sender, deliver)], delivered)
}
