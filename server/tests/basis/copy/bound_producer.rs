//! Bound production and proxy delivery across Unit exit and last-grant closure.

use limen_server::basis::copy::Queue;
use limen_server::cross::admission;
use {
    limen_server::{
        basis::{
            cage::{self, CageStorage, CopyDelivery, LocalHandle, ObjectSlot},
            copy::{
                Error as CopyError, Limits, Permit, ProducerId, PullOutcome, PullSlot, QueueId,
                QueueObservation, QueueOwner, ReservationId, Rights,
            },
            pend::{HoldingSlot, RootSupply},
            unit::End,
        },
        cross::{
            continuation::Current,
            holding::CageSource,
            message::{Error, ServiceProgress},
        },
        utils::sync::treaty::{TurnLock, TurnMode::Fast},
    },
    metal::boot::treaty::write,
};

static HOME: CageStorage = CageStorage::new();
static SPACE: CageStorage = CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<2>> = ObjectSlot::new();
static QUEUE: Queue<2> = Queue::new();
static ROOT: HoldingSlot<Permit> = HoldingSlot::new();
static INPUT: TurnLock<Option<(QueueId, LocalHandle)>> = TurnLock::new(None);
static DESTINATION: TurnLock<Option<(CopyDelivery, bool)>> = TurnLock::new(None);
static PULL: PullSlot = PullSlot::new();
static ORIGINAL: TurnLock<Option<ReservationId>> = TurnLock::new(None);

fn abandoned(current: &mut Current) -> u64 {
    let (id, handle) = INPUT.acquire(|input| input.unwrap()).unwrap();
    for length in [0, limen_server::basis::copy::INLINE_BYTES + 1] {
        assert_eq!(
            QUEUE.reserve_inline_from(current, handle, id, length, Fast),
            Err(Error::Copy(CopyError::Capacity))
        );
    }
    let reservation = QUEUE
        .reserve_inline_from(current, handle, id, 2, Fast)
        .unwrap();
    ORIGINAL
        .acquire(|slot| assert!(slot.replace(reservation).is_none()))
        .unwrap();
    91
}

fn successor(current: &mut Current) -> u64 {
    let (id, handle) = INPUT.acquire(|input| input.unwrap()).unwrap();
    let original = ORIGINAL.acquire(|slot| slot.unwrap()).unwrap();
    assert_eq!(
        QUEUE.publish_inline_from(current, handle, original, b"NO", Fast),
        Err(Error::Copy(CopyError::Conflict))
    );
    let reservation = QUEUE
        .reserve_inline_from(current, handle, id, 2, Fast)
        .unwrap();
    QUEUE
        .publish_inline_from(current, handle, reservation, b"OK", Fast)
        .unwrap();
    92
}

fn proxy(current: &mut Current) -> u64 {
    let (id, handle) = INPUT.acquire(|input| input.unwrap()).unwrap();
    let (destination, deliver) = DESTINATION.acquire(|slot| slot.take().unwrap()).unwrap();
    let key = QUEUE
        .claim_from(current, handle, id, destination, &PULL, Fast)
        .unwrap();
    assert!(
        QUEUE
            .claim_from(current, handle, id, destination, &PULL, Fast)
            .unwrap()
            == key
    );
    assert_eq!(QUEUE.advance_claim(id, Fast), Ok(false));
    if deliver {
        assert_eq!(QUEUE.receive(key, Fast), Ok(PullOutcome::Delivered));
    }
    93
}

#[inline(never)]
fn run_proxy(space: &cage::CageOwner, destination: CopyDelivery, deliver: bool) {
    let runtime = super::execution();
    DESTINATION
        .acquire(|slot| assert!(slot.replace((destination, deliver)).is_none()))
        .unwrap();
    let unit = unsafe {
        limen_server::cross::founding::create_in_cage(&runtime.units, proxy, space.reference())
    }
    .unwrap();
    admission::submit(&runtime.units, &runtime.room, unit).unwrap();
    super::finish(unit, super::dispatch(unit), 93);
    assert_eq!(runtime.units.reap(unit), Ok(End::Returned { value: 93 }));
}

fn close(owner: &cage::CageOwner) {
    owner.begin_close().unwrap();
    assert!((0..16).any(|_| owner.advance_close(Fast).unwrap() == cage::CloseProgress::Retired));
}

#[inline(never)]
pub(super) fn check() {
    let runtime = super::execution();
    let home = HOME.create().unwrap();
    let space = SPACE.create().unwrap();
    let (owner, root, _) = QUEUE
        .create(Limits {
            message_bytes: 2,
            queued_bytes: 4,
        })
        .unwrap()
        .publish_in(
            home.directory(),
            &OBJECT,
            Rights::ALL,
            RootSupply::new(super::queue_material::supply(), &ROOT),
            Fast,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let id = owner.id();
    let receive = space.reserve().unwrap();
    let handle = QUEUE
        .share_permit_to_cage(root, &space, receive, Fast)
        .unwrap();
    space.receipts().forget(receive).unwrap();
    INPUT.acquire(|input| *input = Some((id, handle))).unwrap();

    let first = unsafe {
        limen_server::cross::founding::create_in_cage(&runtime.units, abandoned, space.reference())
    }
    .unwrap();
    admission::submit(&runtime.units, &runtime.room, first).unwrap();
    super::finish(first, super::dispatch(first), 91);
    assert_eq!(runtime.units.reap(first), Ok(End::Returned { value: 91 }));
    let next = unsafe {
        limen_server::cross::founding::create_in_cage(&runtime.units, successor, space.reference())
    }
    .unwrap();
    assert_ne!(first, next);
    admission::submit(&runtime.units, &runtime.room, next).unwrap();
    super::finish(next, super::dispatch(next), 92);
    assert_eq!(runtime.units.reap(next), Ok(End::Returned { value: 92 }));

    assert_eq!(QUEUE.peek(id, root, Fast), Ok(QueueObservation::Waiting));
    assert!((0..2).any(|_| QUEUE.advance_producer(id, Fast).unwrap()));
    let ready = QUEUE.peek(id, root, Fast).unwrap();
    let QueueObservation::Ready { message, length: 2 } = ready else {
        panic!("missing publication");
    };

    // The original proxy exits without returning its key. The installed
    // holding remains live and is shared with the next proxy generation.
    let old = home.reserve_bytes(id, 2).unwrap();
    run_proxy(&space, home.copy_delivery(old).unwrap(), false);
    let lost = PULL.current().unwrap().unwrap();
    assert!(matches!(
        QUEUE.receive(lost, Fast),
        Err(Error::Copy(CopyError::Unit(
            limen_server::basis::unit::Error::Gone | limen_server::basis::unit::Error::NotLive
        )))
    ));
    assert_eq!(QUEUE.service(id, Fast), Ok(ServiceProgress::Open));
    assert_eq!(lost.recall(), Ok(Some(PullOutcome::Cancelled)));
    assert_eq!(
        home.receipts().bytes_result(old),
        Err(cage::Error::Cancelled)
    );
    assert_eq!(QUEUE.peek(id, root, Fast), Ok(ready));
    home.receipts().forget(old).unwrap();
    lost.forget().unwrap();

    // A lost successful return survives the proxy, and acknowledging it
    // cannot consume the independent receiver result.
    let target = home.reserve_bytes(id, 2).unwrap();
    run_proxy(&space, home.copy_delivery(target).unwrap(), true);
    let key = PULL.current().unwrap().unwrap();
    assert_eq!(lost.recall(), Err(CopyError::Gone));
    assert_eq!(QUEUE.service(id, Fast), Ok(ServiceProgress::Open));
    assert_eq!(QUEUE.peek(id, root, Fast), Ok(QueueObservation::Empty));
    assert_eq!(QUEUE.recover(key, Fast), Ok(PullOutcome::Delivered));
    key.forget().unwrap();
    let result = home.receipts().bytes_result(target).unwrap().unwrap();
    assert_eq!(result.message, message);
    assert_eq!(result.producer, ProducerId::Unit(next));
    assert_eq!(result.as_slice(), b"OK");
    home.receipts().forget(target).unwrap();
    write("PASS copy proxy exit, exact redelivery and independent receipt\n");

    CageSource::from_owner(&space)
        .release(handle, Fast)
        .unwrap();
    close(&space);
    root.release().unwrap();
    assert!((0..8).any(|_| QUEUE.service(id, Fast).unwrap() == ServiceProgress::Retired));
    super::queue_material::reclaim(owner.publication(), root.pend_id(), Fast);
    close(&home);
    let returned = OBJECT.returned().unwrap().unwrap();
    assert_eq!(returned.take().unwrap().id(), id);
    returned.retire(Fast).unwrap();
    write("PASS copy bound producer exit and last-grant closure\n");
}
