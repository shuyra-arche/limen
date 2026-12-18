use core::mem::MaybeUninit;

use limen_server::basis::copy::Queue;
use {
    limen_server::{
        basis::{
            cage::{CageOwner, CageStorage, CopyReceive, Error as CageError},
            cell::{CellPermit, CellStorage, UseStorage},
            copy::{
                self, CloseProgress, Limits, MessageId, PayloadSlot, Permit, PullKey, PullOutcome,
                PullSlot, QueueId, Rights,
            },
            flat::{FlatRetirement, FlatStorage, SlotStorage},
            pend::{self, HoldingAccess, HoldingSlot, Pend, RootSupply, initial::Handle},
        },
        cross::{
            holding::CageSource,
            message::{Error as DeliveryError, read_payload, select_payload},
        },
        utils::{
            allocator::treaty::{
                MappedStorage, Plot, Retired, Returned,
                pool::{self, Reservation, Stable},
            },
            sync::treaty::TurnMode::Fast,
        },
    },
    metal::boot::treaty::write,
};

use limen_server::basis::{cage::ObjectSlot, copy::QueueOwner};
static HOME: limen_server::basis::cage::CageStorage = limen_server::basis::cage::CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<2>> = ObjectSlot::new();
static QUEUE: Queue<2> = Queue::new();
static ROOT: HoldingSlot<Permit> = HoldingSlot::new();
static RECEIVER: CageStorage = CageStorage::new();
static UNAVAILABLE: CageStorage = CageStorage::new();
static REQUEST: PullSlot = PullSlot::new();
static RETIREMENT: FlatRetirement = FlatRetirement::new();
static mut SLOTS: SlotStorage<1> = SlotStorage::new();
static mut ACCESSES: UseStorage<1> = UseStorage::new();
static mut FLAT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
static mut CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
static mut PAYLOAD: MaybeUninit<PayloadSlot> = MaybeUninit::uninit();

pub(super) unsafe fn initialize() -> &'static PayloadSlot {
    let flat =
        unsafe { (&mut *(&raw mut FLAT)).write(FlatStorage::new(&mut *(&raw mut SLOTS)).unwrap()) };
    let cell = unsafe {
        (&mut *(&raw mut CELL)).write(CellStorage::for_general(&mut *(&raw mut ACCESSES)).unwrap())
    };
    unsafe {
        (&mut *(&raw mut PAYLOAD)).write(PayloadSlot::new(
            flat,
            cell,
            &RETIREMENT,
            super::copy_material::select_supply(),
            super::copy_material::read_supply(),
        ))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Scenario {
    Capabilities,
    Bytes,
    Close,
    Retained,
}

pub(super) unsafe fn check(
    payload: &'static PayloadSlot,
    allocation: Plot,
    authority: Handle,
    scenario: Scenario,
) -> Returned {
    let capacity = super::copy_material::payload_capacity();
    let owner = QUEUE
        .create(Limits {
            message_bytes: 128,
            queued_bytes: 130,
        })
        .unwrap();
    let home = HOME.create().unwrap();
    let (owner, authority_queue, _) = owner
        .publish_in(
            home.directory(),
            &OBJECT,
            Rights::ALL,
            RootSupply::new(super::queue_material::supply(), &ROOT),
            Fast,
        )
        .map_err(|(_, error)| error)
        .unwrap();
    let queue = owner.id();
    let (receiver, original, length, expected) = unsafe {
        produce(
            payload,
            allocation,
            authority,
            scenario,
            queue,
            authority_queue,
        )
    };
    reject_delivery(queue, authority_queue);

    let mut returned = None;
    unsafe {
        deliver(
            payload,
            scenario,
            queue,
            authority_queue,
            &receiver,
            original,
            length,
            &expected,
            capacity,
            &mut returned,
        )
    };
    receiver.begin_close().unwrap();
    close(&receiver);

    let original = unsafe { finish_payload(payload, &mut returned, scenario, capacity) };
    authority_queue.release().unwrap();
    super::queue_material::reclaim(owner.publication(), authority_queue.pend_id(), Fast);
    home.begin_close().unwrap();
    close(&home);
    let returned = OBJECT.returned().unwrap().unwrap();
    assert_eq!(returned.take().unwrap().id(), queue);
    returned.retire(Fast).unwrap();
    write("PASS copy lifecycle and physical return\n");
    original
}

// Keep publication material and the promotion attempt in their own frame.
// The dispatcher must not retain those temporaries through delivery or return.
#[inline(never)]
unsafe fn produce(
    payload: &'static PayloadSlot,
    allocation: Plot,
    authority: Handle,
    scenario: Scenario,
    queue: QueueId,
    authority_queue: HoldingAccess<Permit>,
) -> (CageOwner, MessageId, usize, [u8; 128]) {
    let promote = scenario == Scenario::Bytes;
    let physical = allocation.physical();
    let storage = unsafe { MappedStorage::prepare(allocation, super::memory::mapped(physical)) }
        .map_err(|(_, _, error)| error)
        .unwrap();
    let inline = QUEUE.reserve(queue, authority_queue, 2, Fast).unwrap();
    let length = if promote { 64 } else { 128 };
    let message = QUEUE.reserve(queue, authority_queue, length, Fast).unwrap();
    let mut input = [0xb5; 128];
    input[length - 1] = 0x63;
    let expected = input;
    let (original, promotion) = if promote {
        let original = QUEUE
            .publish(message, authority_queue, &input[..length], Fast)
            .unwrap();
        let (material, error) = QUEUE
            .promote(original, authority_queue, authority, storage, payload, Fast)
            .err()
            .unwrap();
        assert_eq!(error, copy::Error::Busy);
        (original, Some(material))
    } else {
        let original = QUEUE
            .publish_payload(
                message,
                authority_queue,
                authority,
                storage,
                &input[..length],
                payload,
                Fast,
            )
            .map_err(|(_, error)| error)
            .unwrap();
        (original, None)
    };
    input.fill(0);
    core::hint::black_box(input);
    QUEUE.publish(inline, authority_queue, b"AB", Fast).unwrap();

    let receiver = RECEIVER.create().unwrap();
    let bytes = receiver.reserve_bytes(queue, 2).unwrap();
    let key = QUEUE
        .claim(queue, authority_queue, &receiver, bytes, &REQUEST, Fast)
        .unwrap();
    let result = QUEUE.receive(key, Fast).unwrap();
    assert_eq!(key.recall(), Ok(Some(result)));
    assert_eq!(
        receiver
            .receipts()
            .bytes_result(bytes)
            .unwrap()
            .unwrap()
            .as_slice(),
        b"AB"
    );
    receiver.receipts().forget(bytes).unwrap();
    key.forget().unwrap();

    if let Some(storage) = promotion {
        QUEUE
            .promote(original, authority_queue, authority, storage, payload, Fast)
            .map_err(|(_, error)| error)
            .unwrap();
    }

    (receiver, original, length, expected)
}

#[inline(never)]
fn reject_delivery(queue: QueueId, authority_queue: HoldingAccess<Permit>) {
    let unavailable = UNAVAILABLE.create().unwrap();
    let rejected = unavailable.reserve_payload(queue, 128).unwrap();
    let key = QUEUE
        .claim(
            queue,
            authority_queue,
            &unavailable,
            rejected,
            &REQUEST,
            Fast,
        )
        .unwrap();
    unavailable.begin_close().unwrap();
    assert_eq!(
        QUEUE.receive(key, Fast),
        Err(DeliveryError::Cage(CageError::Shutting))
    );
    assert_eq!(QUEUE.advance_claim(queue, Fast), Ok(true));
    assert_eq!(QUEUE.recover(key, Fast), Ok(PullOutcome::Cancelled));
    assert!(matches!(
        unavailable.receipts().payload_result(rejected),
        Err(CageError::Cancelled)
    ));
    unavailable.receipts().cancel(rejected).unwrap();
    unavailable.receipts().forget(rejected).unwrap();
    key.forget().unwrap();
    close(&unavailable);
}

#[inline(never)]
unsafe fn deliver(
    payload: &'static PayloadSlot,
    scenario: Scenario,
    queue: QueueId,
    authority_queue: HoldingAccess<Permit>,
    receiver: &CageOwner,
    original: MessageId,
    length: usize,
    expected: &[u8; 128],
    capacity: [usize; 2],
    returned: &mut Option<Retired>,
) {
    let promote = scenario == Scenario::Bytes;
    let target = if promote {
        receiver.reserve_bytes(queue, length).unwrap()
    } else {
        receiver.reserve_payload(queue, length).unwrap()
    };
    let key = QUEUE
        .claim(queue, authority_queue, receiver, target, &REQUEST, Fast)
        .unwrap();
    if scenario == Scenario::Close {
        QUEUE.delete(queue, authority_queue, Fast).unwrap();
        assert_eq!(
            QUEUE.receive(key, Fast),
            Err(DeliveryError::Copy(copy::Error::Shutting))
        );
        assert_eq!(QUEUE.advance_close(queue, Fast), Ok(CloseProgress::Pending));
        assert_eq!(key.recall(), Ok(Some(PullOutcome::Cancelled)));
        assert_eq!(QUEUE.advance_close(queue, Fast), Ok(CloseProgress::Pending));
        assert_eq!(QUEUE.advance_close(queue, Fast), Ok(CloseProgress::Retired));
        assert!(matches!(
            receiver.receipts().payload_result(target),
            Err(CageError::Cancelled)
        ));
        receiver.receipts().cancel(target).unwrap();
        receiver.receipts().forget(target).unwrap();
        key.forget().unwrap();
    } else {
        if scenario == Scenario::Capabilities {
            deny_delivery_without_read_record(receiver, target, key);
        }
        let received = QUEUE.receive(key, Fast).unwrap();
        if matches!(scenario, Scenario::Capabilities | Scenario::Retained) {
            assert_eq!(
                super::copy_material::payload_capacity(),
                [capacity[0] - 1, capacity[1] - 1]
            );
        } else {
            assert_eq!(super::copy_material::payload_capacity(), capacity);
        }
        assert_eq!(received, PullOutcome::Delivered);
        assert_eq!(QUEUE.receive(key, Fast), Ok(received));
        QUEUE.delete(queue, authority_queue, Fast).unwrap();
        assert_eq!(QUEUE.advance_close(queue, Fast), Ok(CloseProgress::Retired));
        assert_eq!(key.recall(), Ok(Some(received)));
        key.forget().unwrap();

        let producer = copy::ProducerId::Kernel(authority_queue.pend_id());
        if promote {
            let result = receiver.receipts().bytes_result(target).unwrap().unwrap();
            assert_eq!(result.message, original);
            assert_eq!(result.producer, producer);
            assert_eq!(result.as_slice(), &expected[..length]);
            receiver.receipts().forget(target).unwrap();
        } else {
            let result = receiver.receipts().payload_result(target).unwrap().unwrap();
            assert_eq!(result.message(), original);
            assert_eq!(result.producer, producer);
            assert_eq!(result.length(), length);
            if scenario != Scenario::Retained {
                receiver.receipts().forget(target).unwrap();
            }
            let source = CageSource::from_owner(receiver);
            assert!(select_payload(source, result, 64, 64, Fast).is_ok());
            assert!(select_payload(source, result, 64, 65, Fast).is_err());
            let mut output = [0; 64];
            read_payload(source, result, 0, &mut output, Fast).unwrap();
            assert_eq!(output, expected[..64]);
            read_payload(source, result, 64, &mut output, Fast).unwrap();
            assert_eq!(output, expected[64..]);
            assert!(read_payload(source, result, 65, &mut output, Fast).is_err());

            assert_eq!(
                unsafe { payload.advance_retirement(returned, Fast) },
                Ok(CloseProgress::Pending)
            );
            source.release(result.select, Fast).unwrap();
            assert!(select_payload(source, result, 0, 64, Fast).is_err());
            read_payload(source, result, 0, &mut output, Fast).unwrap();
            assert_eq!(output, expected[..64]);
            assert_eq!(
                unsafe { payload.advance_retirement(returned, Fast) },
                Ok(CloseProgress::Pending)
            );
            assert_eq!(
                unsafe { payload.advance_retirement(returned, Fast) },
                Ok(CloseProgress::Pending)
            );
            assert!(returned.is_none());
            // SELECT has now detached. The independent READ still covers
            // the last initialized byte, with no access to page padding.
            let mut last = [0];
            read_payload(source, result, length - 1, &mut last, Fast).unwrap();
            assert_eq!(last, [expected[length - 1]]);
            assert!(read_payload(source, result, length, &mut last, Fast).is_err());
            assert_eq!(last, [expected[length - 1]]);
            source.release(result.read, Fast).unwrap();
            if scenario == Scenario::Retained {
                retained_pair(receiver, target, result);
            }
            let unchanged = output;
            assert!(read_payload(source, result, 0, &mut output, Fast).is_err());
            assert_eq!(output, unchanged);
        }
    }
}

// Both slots have been released. Reserve them again before reading the
// retained result. Its historical keys must not authorize new operations.
#[inline(never)]
fn retained_pair(
    receiver: &CageOwner,
    target: CopyReceive,
    original: limen_server::basis::cage::PayloadResult,
) {
    let next = receiver.reserve_initial(2).unwrap();
    let history = receiver.receipts().payload_result(target).unwrap().unwrap();
    assert_eq!(history.message(), original.message());
    assert_eq!(history.producer, original.producer);
    assert_eq!(history.select, original.select);
    assert_eq!(history.read, original.read);
    assert_eq!(
        receiver.expose_handle(history.select),
        Err(CageError::StaleHandle)
    );
    assert_eq!(
        receiver.expose_handle(history.read),
        Err(CageError::StaleHandle)
    );
    receiver.receipts().forget(target).unwrap();
    assert!(receiver.receipts().initial_result(next).unwrap().is_none());
    receiver.receipts().cancel(next).unwrap();
    receiver.receipts().forget(next).unwrap();
    write("PASS copy retained handles original-pair=1 stale-after-reuse=1\n");
}

#[inline(never)]
unsafe fn finish_payload(
    payload: &'static PayloadSlot,
    returned: &mut Option<Retired>,
    scenario: Scenario,
    capacity: [usize; 2],
) -> Returned {
    for _ in 0..12 {
        if unsafe { payload.advance_retirement(returned, Fast) }.unwrap() == CloseProgress::Retired
        {
            let count = usize::from(matches!(
                scenario,
                Scenario::Capabilities | Scenario::Retained
            ));
            assert_eq!(
                super::copy_material::payload_capacity(),
                [capacity[0] - count, capacity[1] - count]
            );
            super::copy_material::reclaim_payload(count);
            assert_eq!(super::copy_material::payload_capacity(), capacity);
            let mut receipt = None;
            unsafe { returned.take().unwrap().begin_return(&mut receipt) }
                .ok()
                .unwrap();
            let receipt = receipt.unwrap();
            let original = receipt.finish(Fast).unwrap();
            receipt.acknowledge().unwrap();
            return original;
        }
    }
    panic!("physical Copy retirement did not settle");
}

// Reject the whole two-root delivery when its second typed supplier
// cannot publish. The real reservations are retained and cancelled, not
// synthetic counters. The caller retries the same original Pull.
#[inline(never)]
fn deny_delivery_without_read_record(receiver: &CageOwner, target: CopyReceive, key: PullKey) {
    type Record = Stable<Pend<CellPermit>>;
    const MAX: usize = 4096 / size_of::<Record>();
    static mut RESERVED: [Option<Reservation<'static, 'static, Record>>; MAX] =
        [const { None }; MAX];
    let slots = unsafe { &mut *(&raw mut RESERVED) };
    let read = super::copy_material::read_records();
    let original = super::copy_material::payload_capacity();
    assert!(original[1] > 0 && original[1] <= slots.len());
    for slot in &mut slots[..original[1]] {
        assert!(slot.is_none());
        read.reserve(slot).unwrap();
    }
    assert_eq!(
        QUEUE.receive(key, Fast),
        Err(DeliveryError::Copy(copy::Error::Pend(pend::Error::Pool(
            pool::Error::Full
        ))))
    );
    assert_eq!(key.recall(), Ok(None));
    assert!(
        receiver
            .receipts()
            .payload_result(target)
            .unwrap()
            .is_none()
    );
    assert_eq!(super::copy_material::payload_capacity(), [original[0], 0]);
    for slot in &mut slots[..original[1]] {
        slot.take().unwrap().cancel().ok().unwrap();
    }
    assert_eq!(super::copy_material::payload_capacity(), original);
}

fn close(owner: &limen_server::basis::cage::CageOwner) {
    for _ in 0..16 {
        if owner.advance_close(Fast).unwrap() == limen_server::basis::cage::CloseProgress::Retired {
            return;
        }
    }
    panic!("Copy Cage did not retire");
}
