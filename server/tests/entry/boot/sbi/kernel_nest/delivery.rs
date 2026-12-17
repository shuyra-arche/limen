//! The image retains the original role and queue owners throughout startup.
use super::{
    super::{DECKS, PAGE, extent, mapped, pend},
    runtime,
};
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectSlot},
        copy::{
            self, Limits, MessageId, Permit, Queue, QueueId, QueueObservation, QueueOwner, Rights,
        },
        pend::{
            HoldingAccess, HoldingSlot, RecordCursor, RecordDiscovery, RootSupply,
            role::{Class, Issuer, Limit, RolePermit},
        },
    },
    entry::boot::{Partner, Payload, Service},
    units::delivery::{Domain, Messages, Peer, Provider, Startup},
    utils::{
        allocator::treaty::Allowance,
        sync::treaty::{TurnLock, TurnMode::Fast},
    },
};
use metal::boot::treaty::write;

const MESSAGE: &[u8] = b"queued";
static QUEUE: Queue<1> = Queue::new();
static SLOT: ObjectSlot<QueueOwner<1>> = ObjectSlot::new();
static RESULT: TurnLock<Option<Peer<1, 1, 1>>> = TurnLock::new(None);
struct Owner {
    home: &'static CageOwner,
    other: &'static CageOwner,
    roles: pend::Funding<RolePermit>,
    issuers: [&'static Issuer; 3],
    copies: pend::Funding<Permit>,
    id: QueueId,
    pull: HoldingAccess<Permit>,
    push: HoldingAccess<Permit>,
    message: MessageId,
}
static mut OWNER: Option<Owner> = None;

// Called once on the permanent stack, before either endpoint can run.
pub(super) unsafe fn configure(
    payload: &mut Payload,
    allowance: &'static Allowance,
    partner: Option<&'static mut Partner>,
) {
    static HOME: CageStorage = CageStorage::new();
    static OTHER: CageStorage = CageStorage::new();
    static mut CAGES: MaybeUninit<[CageOwner; 2]> = MaybeUninit::uninit();
    static mut ISSUERS: MaybeUninit<[Issuer; 3]> = MaybeUninit::uninit();
    static mut ROLES: pend::Storage<RolePermit> = pend::Storage::new();
    static mut COPIES: pend::Storage<Permit> = pend::Storage::new();
    static PULL: HoldingSlot<Permit> = HoldingSlot::new();
    static PUSH: HoldingSlot<Permit> = HoldingSlot::new();
    static mut SERVICE: MaybeUninit<Provider<1, 1, 1>> = MaybeUninit::uninit();
    static mut INPUT: MaybeUninit<Startup<1, 1, 1>> = MaybeUninit::uninit();

    let [home, other] = unsafe {
        &*(&mut *(&raw mut CAGES)).write([HOME.create().unwrap(), OTHER.create().unwrap()])
    };
    let issuers = unsafe {
        (&mut *(&raw mut ISSUERS)).write(
            [Class::RECEIVE, Class::BRANCH, Class::DELIVER]
                .map(|class| Issuer::new(Limit::new(class, 0).unwrap())),
        )
    }
    .each_ref();
    // Deck and private-stack grants occupy the first four retained pages.
    let start = DECKS + 4 * PAGE;
    let roles = unsafe {
        (&mut *(&raw mut ROLES)).fund(allowance, extent(start, start + 2 * PAGE), mapped)
    };
    let copies = unsafe {
        (&mut *(&raw mut COPIES)).fund(
            allowance,
            extent(start + 2 * PAGE, start + 4 * PAGE),
            mapped,
        )
    };
    let (queue, pull, _) = QUEUE
        .create(Limits {
            message_bytes: 96,
            queued_bytes: 96,
        })
        .unwrap()
        .publish_in(
            other.directory(),
            &SLOT,
            Rights::PULL,
            RootSupply::new(copies.pend, &PULL),
            Fast,
        )
        .map_err(|(_, err)| err)
        .unwrap();
    let id = queue.id();
    // This independent root stays with the image owner. Neither startup
    // audience receives the right to produce or inspect the queue.
    let (push, _) = queue
        .issue(
            pull,
            Rights::PUSH.union(Rights::PEEK),
            RootSupply::new(copies.pend, &PUSH),
            Fast,
        )
        .unwrap();
    let reservation = QUEUE.reserve(id, push, MESSAGE.len(), Fast).unwrap();
    let message = QUEUE.publish(reservation, push, MESSAGE, Fast).unwrap();
    let owner = Owner {
        home,
        other,
        roles,
        issuers,
        copies,
        id,
        pull,
        push,
        message,
    };
    let storage = unsafe { &mut *(&raw mut SERVICE) };
    payload.work = &mut [];
    payload.services[1] = if let Some(peer) = partner {
        static mut PAIRED: MaybeUninit<Startup<1, 1, 1, ()>> = MaybeUninit::uninit();
        let input = unsafe { &mut *(&raw mut PAIRED) };
        Service::paired(input.write(owner.material((), storage)), peer)
    } else {
        let input = unsafe { &mut *(&raw mut INPUT) };
        Service::delivery(input.write(owner.material(other, storage)))
    };
    unsafe { (&raw mut OWNER).write(Some(owner)) };
}

impl Owner {
    fn material<P>(
        &self,
        peer: P,
        storage: &'static mut MaybeUninit<Provider<1, 1, 1>>,
    ) -> Startup<1, 1, 1, P> {
        Startup {
            first: if super::COPY {
                Domain::Copy
            } else {
                Domain::Cage
            },
            peer,
            result: &RESULT,
            home: self.home,
            records: self.roles.pend,
            issuers: self.issuers,
            messages: Messages {
                identity: [9, 8],
                queue: &QUEUE,
                id: self.id,
                identify: |_, _| Some(([11, 12], [13, 14])),
            },
            pull: self.pull,
            storage,
        }
    }
}

pub(super) fn finish() -> ! {
    let Owner {
        home,
        other,
        roles,
        issuers,
        copies,
        id,
        pull,
        push,
        message,
    } = unsafe { (&mut *(&raw mut OWNER)).take().unwrap() };
    let peer = RESULT.acquire(|p| p.take()).unwrap().unwrap();
    assert_eq!(matches!(peer.domain, Domain::Cage), super::COPY);
    assert_ne!(peer.handles[0], peer.handles[1]);
    assert!(peer.handles.iter().all(|word| *word != 0));
    // There is only one receive position. A stale entry would advance now.
    assert_eq!(peer.provider.advance_receives(), Ok(false));
    if super::PAIRED {
        assert_eq!(QUEUE.peek(id, push, Fast), Ok(QueueObservation::Empty));
        assert_eq!(peer.provider.advance_history(Domain::Copy), Ok(false));
    } else {
        assert_eq!(
            QUEUE.peek(id, push, Fast),
            Ok(QueueObservation::Ready {
                message,
                length: MESSAGE.len()
            })
        );
    }
    push.release().unwrap();
    pull.release().unwrap();
    for cage in [other, home] {
        cage.begin_close().unwrap();
        assert!((0..128).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    for issuer in issuers {
        let returned = issuer.returned().unwrap().unwrap();
        returned.take().unwrap();
        let RecordDiscovery::Found(root) = returned
            .discover_root(roles.pend, &mut RecordCursor::default(), 64)
            .unwrap()
        else {
            panic!("missing role root")
        };
        root.reclaim(Fast).unwrap();
        returned.retire(Fast).unwrap();
    }
    let returned = SLOT.returned().unwrap().unwrap();
    returned.take().unwrap().begin_close().unwrap();
    assert!(
        (0..64).any(|_| QUEUE.advance_close(id, Fast).unwrap() == copy::CloseProgress::Retired)
    );
    let mut cursor = RecordCursor::default();
    for _ in 0..2 {
        let RecordDiscovery::Found(root) = returned
            .discover_root(copies.pend, &mut cursor, 64)
            .unwrap()
        else {
            panic!("missing queue root")
        };
        root.reclaim(Fast).unwrap();
    }
    returned.retire(Fast).unwrap();
    unsafe {
        roles.finish();
        copies.finish()
    };
    if super::PAIRED {
        write(
            "PASS startup pair: two private Users, original Bytes delivered, no business Forget, six route roots and all grants returned\n",
        );
    } else if super::COPY {
        write(
            "PASS startup Copy: reversed PULL and Deliver denied, missing reservation rejected, original queue head retained and grants refunded\n",
        );
    } else {
        write(
            "PASS startup Cage: real Reserve and Inspect, no business Forget, idle retirement and grant refund\n",
        );
    }
    runtime::finish()
}
