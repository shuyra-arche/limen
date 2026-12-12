//! Ordered direct edges survive supervisor exit and settle on child completion.

use super::{dispatch, execution, finish};
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::founding::Error as FoundingError;
use limen_server::{
    basis::unit::{End, Error as UnitError, Lifecycle, Origin, UnitId},
    utils::sync::treaty::TurnLock,
};

static UNSUPERVISED: TurnLock<Option<UnitId>> = TurnLock::new(None);

fn returned(value: u64) -> End {
    End::Returned { value }
}

fn child(current: &mut Current) -> u64 {
    let grandchild = unsafe { current.create_child(|_| 30, Some(current.id())) }.unwrap();
    assert_eq!(execution().units.member(current.id()), Ok(Some(grandchild)));
    20
}

fn parent(current: &mut Current) -> u64 {
    let original = unsafe { current.create_child(child, Some(current.id())) }.unwrap();
    assert_eq!(execution().units.member(current.id()), Ok(Some(original)));
    // A refused second publication leaves the first edge intact.
    assert_eq!(
        unsafe { current.create_child(child, Some(current.id())) },
        Err(FoundingError::Capacity)
    );
    assert_eq!(execution().units.member(current.id()), Ok(Some(original)));
    10
}

fn unsupervised(current: &mut Current) -> u64 {
    let child = unsafe { current.create_child(|_| 42, None) }.unwrap();
    UNSUPERVISED.acquire(|slot| *slot = Some(child)).unwrap();
    40
}

pub(super) fn check() {
    let execution = execution();
    let units = &execution.units;
    let room = &execution.room;
    let supervisor = unsafe { limen_server::cross::founding::create(units, parent) }.unwrap();
    assert_eq!(units.origin(supervisor), Ok(Origin::default()));
    assert_eq!(units.drained(supervisor), Ok(false));
    admission::submit(units, room, supervisor).unwrap();
    let leaving = dispatch(supervisor);
    let member = units.member(supervisor).unwrap().unwrap();
    let origin = Origin {
        creator: Some(supervisor),
        supervisor: Some(supervisor),
    };
    assert_eq!(units.origin(member), Ok(origin));
    assert_eq!(units.lifecycle(supervisor), Ok(Lifecycle::Ending));
    assert_eq!(
        unsafe { limen_server::cross::founding::create_supervised(units, child, supervisor) },
        Err(FoundingError::UnitNotLive)
    );
    finish(supervisor, leaving, 10);
    assert_eq!(units.reap(supervisor), Err(UnitError::MembersRemaining));
    assert_eq!(units.drained(supervisor), Ok(false));
    assert_eq!(units.lifecycle(member), Ok(Lifecycle::Living));
    admission::submit(units, room, member).unwrap();
    let leaving = dispatch(member);
    let grandchild = units.member(member).unwrap().unwrap();
    assert_eq!(units.member(supervisor), Ok(Some(member)));
    finish(member, leaving, 20);
    assert_eq!(units.member(supervisor), Ok(None));
    assert_eq!(units.drained(supervisor), Ok(true));
    assert_eq!(units.reap(member), Err(UnitError::MembersRemaining));
    assert_eq!(units.reap(supervisor), Ok(returned(10)));
    assert_eq!(units.origin(member), Ok(origin));
    assert_eq!(
        unsafe { limen_server::cross::founding::create_supervised(units, child, supervisor) },
        Err(FoundingError::Gone)
    );
    admission::submit(units, room, grandchild).unwrap();
    finish(grandchild, dispatch(grandchild), 30);
    assert_eq!(units.reap(member), Ok(returned(20)));
    assert_eq!(units.reap(grandchild), Ok(returned(30)));

    // A creator without a supervision edge can be reaped while its child lives.
    let creator = unsafe { limen_server::cross::founding::create(units, unsupervised) }.unwrap();
    admission::submit(units, room, creator).unwrap();
    finish(creator, dispatch(creator), 40);
    let child = UNSUPERVISED.acquire(Option::take).unwrap().unwrap();
    assert_eq!(units.member(creator), Ok(None));
    assert_eq!(units.reap(creator), Ok(returned(40)));
    assert_eq!(
        units.origin(child),
        Ok(Origin {
            creator: Some(creator),
            supervisor: None
        })
    );
    let appointed =
        unsafe { limen_server::cross::founding::create_supervised(units, |_| 44, child) }.unwrap();
    assert_eq!(
        units.origin(appointed),
        Ok(Origin {
            creator: None,
            supervisor: Some(child)
        })
    );
    admission::submit(units, room, appointed).unwrap();
    finish(appointed, dispatch(appointed), 44);
    assert_eq!(units.member(child), Ok(None));
    assert_eq!(units.drained(child), Ok(false));
    assert_eq!(units.reap(appointed), Ok(returned(44)));
    admission::submit(units, room, child).unwrap();
    finish(child, dispatch(child), 42);
    assert_eq!(units.reap(child), Ok(returned(42)));
}
