//! Fresh publication, independent retentions and shared Cage retirement.

use super::{dispatch, execution, finish};
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::founding::Error as FoundingError;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        cage::{self, CageStorage, CageTarget, CloseProgress},
        unit::End,
    },
    cross::holding::SourceError,
    utils::sync::treaty::TurnMode::Fast,
};

static SPACE: CageStorage = CageStorage::new();
static EXTRA: CageStorage = CageStorage::new();

fn child(current: &mut Current) -> u64 {
    let original = current.cage().unwrap().unwrap();
    assert_eq!(original.counts(), Ok((1, 0)));
    let receive = current
        .cage_source()
        .unwrap()
        .unwrap()
        .reserve_receive()
        .unwrap();
    current.yield_now().unwrap();
    let source = current.cage_source().unwrap().unwrap();
    assert!(current.cage().unwrap() == Some(original));
    assert_eq!(
        source.receive_result(receive),
        Err(SourceError::Cage(cage::Error::Cancelled))
    );
    source.forget_receive(receive).unwrap();
    82
}

fn parent(current: &mut Current) -> u64 {
    let space = current.cage().unwrap().unwrap();
    let (member, owner) = unsafe {
        current.create_bound_child(child, Some(current.id()), CageTarget::Existing(space), None)
    }
    .unwrap();
    assert!(owner.is_none());
    assert!(execution().units.cage(member).unwrap() == Some(space));
    assert_eq!(space.counts(), Ok((2, 0)));

    // The only two continuation stacks are now leased. A failed child
    // publication returns its private Fresh space and leaves no supervisor edge.
    assert!(matches!(
        unsafe { current.create_bound_child(child, None, CageTarget::Fresh(&EXTRA), None) },
        Err(FoundingError::Capacity)
    ));
    let restored = EXTRA
        .create()
        .expect("failed private generation released before Unit End");
    restored.begin_close().unwrap();
    // A closed target remains the rejection even while both stacks are leased.
    assert!(matches!(
        unsafe {
            current.create_bound_child(
                child,
                None,
                CageTarget::Existing(restored.reference()),
                None,
            )
        },
        Err(FoundingError::Cage(cage::Error::Shutting))
    ));
    finish_close(&restored);
    assert_eq!(execution().units.member(current.id()), Ok(Some(member)));
    81
}

pub(super) fn check() {
    let runtime = execution();
    let units = &runtime.units;
    let room = &runtime.room;
    let (creator, owner) = unsafe {
        limen_server::cross::founding::create_bound(
            units,
            parent,
            None,
            CageTarget::Fresh(&SPACE),
            None,
        )
    }
    .unwrap();
    let owner = owner.expect("independent Fresh owner");
    let space = owner.reference();
    assert_eq!(space.counts(), Ok((1, 0)));
    assert!(matches!(SPACE.create(), Err(cage::Error::Installed)));
    admission::submit(units, room, creator).unwrap();
    let left = dispatch(creator);
    let member = units.member(creator).unwrap().unwrap();
    finish(creator, left, 81);
    assert_eq!(space.counts(), Ok((1, 0)));

    let restored = EXTRA.create().expect("failed private generation released");
    restored.begin_close().unwrap();
    finish_close(&restored);
    admission::submit(units, room, member).unwrap();
    let yielded = dispatch(member);
    occupancy_leave::vacate(units, room, &runtime.dispatchers, yielded).unwrap();
    owner.begin_close().unwrap();
    assert!(matches!(
        unsafe {
            limen_server::cross::founding::create_bound(
                units,
                child,
                None,
                CageTarget::Existing(space),
                None,
            )
        },
        Err(FoundingError::Cage(cage::Error::Shutting))
    ));
    // Close visits the reserved receive in slot zero, then waits for the child.
    assert_eq!(owner.advance_close(Fast), Ok(CloseProgress::Pending));
    finish(member, dispatch(member), 82);
    assert_eq!(space.counts(), Ok((0, 0)));
    finish_close(&owner);
    assert_eq!(space.counts(), Err(cage::Error::Gone));
    assert_eq!(units.reap(member), Ok(End::Returned { value: 82 }));
    assert_eq!(units.reap(creator), Ok(End::Returned { value: 81 }));

    let next = SPACE.create().unwrap();
    assert_ne!(next.reference().id(), space.id());
    assert!(matches!(
        unsafe {
            limen_server::cross::founding::create_bound(
                units,
                child,
                None,
                CageTarget::Existing(space),
                None,
            )
        },
        Err(FoundingError::Cage(cage::Error::Gone))
    ));
    next.begin_close().unwrap();
    finish_close(&next);
}

pub(super) fn finish_close(owner: &cage::CageOwner) {
    for _ in 0..16 {
        if owner.advance_close(Fast).unwrap() == CloseProgress::Retired {
            return;
        }
    }
    panic!("original Cage still retained");
}
