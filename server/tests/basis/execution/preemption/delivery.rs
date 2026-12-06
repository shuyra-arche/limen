//! The preempted receiver waits on the FIFO populated by its cooperative peer.

use super::super::super::copy_material;
use core::num::NonZeroUsize;
use guest::execution::Resident;
use limen_server::{
    basis::{
        cage::{self, CageStorage},
        copy::{
            self, CloseProgress, CopyWaits, Limits, Permit, PullOutcome, PullSlot, QueueId, Rights,
        },
        pend::{self, BranchRevoker, HoldingAccess, HoldingSlot, RootSupply},
        sign::{WaitOutcome, WaitResult},
    },
    cross::{
        copy::Queue,
        execution::{self, Current, WaitSet, WaitSource},
    },
    metal::sync::treaty::{TurnLock, TurnMode::Slow},
};

use limen_server::basis::{
    cage::{CopyDelivery, ObjectSlot},
    copy::{PublishedQueue, QueueOwner},
};
static HOME: CageStorage = CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<1, CopyDelivery>> = ObjectSlot::new();
static QUEUE: Queue<1> = Queue::new();
static WAITS: CopyWaits<1> = CopyWaits::new();
pub(super) static SET: WaitSet<1, 1> = WaitSet::new();
static PUSH: HoldingSlot<Permit> = HoldingSlot::new();
static PULL: HoldingSlot<Permit> = HoldingSlot::new();
static REQUEST: PullSlot = PullSlot::new();
static CAGE: CageStorage = CageStorage::new();

#[derive(Clone, Copy)]
struct Endpoints {
    id: QueueId,
    push: HoldingAccess<Permit>,
    pull: HoldingAccess<Permit>,
}

struct Channel {
    endpoints: Endpoints,
    publication: PublishedQueue<1, CopyDelivery>,
}

static CHANNEL: TurnLock<Option<Channel>> = TurnLock::new(None);

fn channel() -> Endpoints {
    CHANNEL
        .acquire(|slot| slot.as_ref().unwrap().endpoints)
        .unwrap()
}

pub(super) fn open() -> BranchRevoker {
    let owner = QUEUE
        .create(Limits {
            message_bytes: 1,
            queued_bytes: 1,
        })
        .unwrap();
    let home = HOME.create().unwrap();
    let owner = owner
        .publish_in(home.directory(), &OBJECT, Slow)
        .map_err(|(_, error)| error)
        .unwrap();
    let (push, revoke) = owner
        .issue(
            Rights::PUSH,
            RootSupply::new(copy_material::supply(), &PUSH),
            Slow,
        )
        .unwrap();
    let (pull, _) = owner
        .issue(
            Rights::PULL.union(Rights::DELETE),
            RootSupply::new(copy_material::supply(), &PULL),
            Slow,
        )
        .unwrap();
    CHANNEL
        .acquire(|slot| {
            *slot = Some(Channel {
                endpoints: Endpoints {
                    id: owner.id(),
                    push,
                    pull,
                },
                publication: owner,
            })
        })
        .unwrap();
    revoke
}

pub(super) fn publish() {
    let queue = channel();
    let slot = QUEUE.reserve(queue.id, queue.push, 1, Slow).unwrap();
    assert_eq!(
        QUEUE.reserve(queue.id, queue.push, 1, Slow),
        Err(copy::Error::Capacity)
    );
    QUEUE.publish(slot, queue.push, b"u", Slow).unwrap();
}

pub(super) fn receive(current: &mut Current) {
    let queue = channel();
    let before = current.occupancy().unwrap();
    let source = WaitSource::Copy {
        queue: &QUEUE,
        id: queue.id,
        waits: &WAITS,
        permit: queue.pull.into(),
    };
    // The resident dispatcher services this set after the peer has published.
    let result = unsafe { current.wait_any(&SET, &[source]) }.unwrap();
    assert_eq!(
        result,
        WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(0)
        }
    );
    let resumed = current.occupancy().unwrap();
    assert_eq!(resumed.admission(), before.admission());
    assert_ne!(resumed, before);

    let cage = CAGE.create().unwrap();
    let bytes = cage.reserve_bytes(queue.id, 1).unwrap();
    let request = QUEUE
        .claim(queue.id, queue.pull, &cage, bytes, &REQUEST, Slow)
        .unwrap();
    let delivery = QUEUE.receive(request, Slow).unwrap();
    assert!(matches!(delivery, PullOutcome::Delivered(_)));
    assert_eq!(request.recall(), Ok(Some(delivery)));
    assert_eq!(
        cage.receipts()
            .bytes_result(bytes)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"u"
    );
    assert_eq!(QUEUE.receive(request, Slow), Ok(delivery));
    request.forget().unwrap();
    cage.receipts().forget(bytes).unwrap();
    cage.begin_close().unwrap();
    for _ in 0..16 {
        if cage.advance_close(Slow).unwrap() == cage::CloseProgress::Retired {
            return;
        }
    }
    panic!("Copy receiver did not retire")
}

pub(super) fn service(runtime: &Resident) -> usize {
    execution::service_waits(
        &runtime.units,
        &runtime.room,
        &runtime.dispatchers,
        &SET,
        NonZeroUsize::MIN,
    )
    .unwrap()
    .settled
}

pub(super) fn revoke(revoke: BranchRevoker) {
    let queue = channel();
    revoke.revoke().unwrap();
    assert_eq!(
        QUEUE.reserve(queue.id, queue.push, 1, Slow),
        Err(copy::Error::Pend(pend::Error::Revoked))
    );
}

pub(super) fn close() {
    let Channel {
        endpoints: queue,
        publication,
    } = CHANNEL.acquire(|slot| slot.take().unwrap()).unwrap();
    QUEUE.delete(queue.id, queue.pull, Slow).unwrap();
    assert_eq!(
        QUEUE.advance_close(queue.id, Slow),
        Ok(CloseProgress::Retired)
    );
    queue.push.release().unwrap();
    queue.pull.release().unwrap();
    copy_material::reclaim(publication.publication(), queue.push.pend_id(), Slow);
    copy_material::reclaim(publication.publication(), queue.pull.pend_id(), Slow);
}
