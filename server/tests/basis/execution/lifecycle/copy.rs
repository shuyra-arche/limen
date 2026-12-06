use core::mem::MaybeUninit;

use limen_server::{
    basis::{
        cage::{CageOwner, CageStorage, CopyReceive, Error as CageError},
        cell::{AccessStorage, CellPermit, CellSlot},
        copy::{
            self, CloseProgress, Limits, PayloadSlot, Permit, PullKey, PullOutcome, PullSlot,
            Rights,
        },
        flat::{FlatRetirement, FlatSlot, HoldingStorage},
        pend::{self, DirectSlot, Pend, initial::Handle},
    },
    cross::{
        cage::CageSource,
        copy::{Error as DeliveryError, Queue, read_payload, select_payload},
    },
    metal::{
        memory::allocator::treaty::{
            Allocation, MappedStorage, Returned,
            pool::{self, Reservation, Stable},
        },
        platform::boot::treaty::write,
        sync::treaty::TurnMode::Fast,
    },
};

use limen_server::basis::{
    cage::{CopyDelivery, ObjectSlot},
    copy::QueueOwner,
};
static HOME: limen_server::basis::cage::CageStorage = limen_server::basis::cage::CageStorage::new();
static OBJECT: ObjectSlot<QueueOwner<2, CopyDelivery>> = ObjectSlot::new();
static QUEUE: Queue<2> = Queue::new();
static ROOT: DirectSlot<Permit> = DirectSlot::new();
static RECEIVER: CageStorage = CageStorage::new();
static UNAVAILABLE: CageStorage = CageStorage::new();
static REQUEST: PullSlot = PullSlot::new();
static RETIREMENT: FlatRetirement = FlatRetirement::new();
static mut HOLDINGS: HoldingStorage<1> = HoldingStorage::new();
static mut ACCESSES: AccessStorage<1> = AccessStorage::new();
static mut FLAT: MaybeUninit<FlatSlot> = MaybeUninit::uninit();
static mut CELL: MaybeUninit<CellSlot> = MaybeUninit::uninit();
static mut PAYLOAD: MaybeUninit<PayloadSlot> = MaybeUninit::uninit();

pub(super) unsafe fn initialize() -> &'static PayloadSlot {
    let flat =
        unsafe { (&mut *(&raw mut FLAT)).write(FlatSlot::new(&mut *(&raw mut HOLDINGS)).unwrap()) };
    let cell = unsafe {
        (&mut *(&raw mut CELL)).write(CellSlot::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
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
}

pub(super) unsafe fn check(
    payload: &'static PayloadSlot,
    allocation: Allocation,
    authority: Handle,
    scenario: Scenario,
) -> Returned {
    let capacity = super::copy_material::payload_capacity();
    let promote = scenario == Scenario::Bytes;
    let physical = allocation.physical();
    let storage = unsafe { MappedStorage::prepare(allocation, super::memory::mapped(physical)) }
        .map_err(|(_, _, error)| error)
        .unwrap();
    let owner = QUEUE
        .create(Limits {
            message_bytes: 128,
            queued_bytes: 130,
        })
        .unwrap();
    let home = HOME.create().unwrap();
    let owner = owner
        .publish_in(home.directory(), &OBJECT, Fast)
        .map_err(|(_, error)| error)
        .unwrap();
    let queue = owner.id();
    let (authority_queue, _) = owner.issue(Rights::ALL, &ROOT, Fast).unwrap();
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
    unavailable.receipts().cancel(rejected).unwrap();
    unavailable.receipts().forget(rejected).unwrap();
    key.forget().unwrap();
    close(&unavailable);

    let target = if promote {
        receiver.reserve_bytes(queue, length).unwrap()
    } else {
        receiver.reserve_payload(queue, length).unwrap()
    };
    let key = QUEUE
        .claim(queue, authority_queue, &receiver, target, &REQUEST, Fast)
        .unwrap();
    let mut returned = None;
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
        assert!(
            receiver
                .receipts()
                .payload_result(target)
                .unwrap()
                .is_none()
        );
        receiver.receipts().cancel(target).unwrap();
        receiver.receipts().forget(target).unwrap();
        key.forget().unwrap();
    } else {
        if scenario == Scenario::Capabilities {
            deny_delivery_without_read_record(&receiver, target, key);
        }
        let received = QUEUE.receive(key, Fast).unwrap();
        if scenario == Scenario::Capabilities {
            assert_eq!(
                super::copy_material::payload_capacity(),
                [capacity[0] - 1, capacity[1] - 1]
            );
        } else {
            assert_eq!(super::copy_material::payload_capacity(), capacity);
        }
        assert!(
            matches!(received, PullOutcome::Delivered(receipt) if receipt.message == original && receipt.length == length)
        );
        assert_eq!(QUEUE.receive(key, Fast), Ok(received));
        QUEUE.delete(queue, authority_queue, Fast).unwrap();
        assert_eq!(QUEUE.advance_close(queue, Fast), Ok(CloseProgress::Retired));
        assert_eq!(key.recall(), Ok(Some(received)));
        key.forget().unwrap();

        if promote {
            assert_eq!(
                receiver
                    .receipts()
                    .bytes_result(target)
                    .unwrap()
                    .unwrap()
                    .as_slice(),
                &expected[..length],
            );
            receiver.receipts().forget(target).unwrap();
        } else {
            let result = receiver.receipts().payload_result(target).unwrap().unwrap();
            assert_eq!(result.length(), 128);
            receiver.receipts().forget(target).unwrap();
            let source = CageSource::from_owner(&receiver);
            assert!(select_payload(source, result, 64, 64, Fast).is_ok());
            assert!(select_payload(source, result, 64, 65, Fast).is_err());
            let mut output = [0; 64];
            read_payload(source, result, 0, &mut output, Fast).unwrap();
            assert_eq!(output, expected[..64]);
            read_payload(source, result, 64, &mut output, Fast).unwrap();
            assert_eq!(output, expected[64..]);
            assert!(read_payload(source, result, 65, &mut output, Fast).is_err());

            assert_eq!(
                unsafe { payload.advance_retirement(&mut returned, Fast) },
                Ok(CloseProgress::Pending)
            );
            source.release(result.select, Fast).unwrap();
            assert!(select_payload(source, result, 0, 64, Fast).is_err());
            read_payload(source, result, 0, &mut output, Fast).unwrap();
            assert_eq!(output, expected[..64]);
            assert_eq!(
                unsafe { payload.advance_retirement(&mut returned, Fast) },
                Ok(CloseProgress::Pending)
            );
            assert_eq!(
                unsafe { payload.advance_retirement(&mut returned, Fast) },
                Ok(CloseProgress::Pending)
            );
            assert!(returned.is_none());
            source.release(result.read, Fast).unwrap();
            let unchanged = output;
            assert!(read_payload(source, result, 0, &mut output, Fast).is_err());
            assert_eq!(output, unchanged);
        }
    }
    receiver.begin_close().unwrap();
    close(&receiver);

    for _ in 0..12 {
        if unsafe { payload.advance_retirement(&mut returned, Fast) }.unwrap()
            == CloseProgress::Retired
        {
            let count = usize::from(scenario == Scenario::Capabilities);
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
            authority_queue.release().unwrap();
            ROOT.reclaim(authority_queue.pend_id(), Fast).unwrap();
            home.begin_close().unwrap();
            close(&home);
            let returned = OBJECT.returned().unwrap().unwrap();
            assert_eq!(returned.take().unwrap().id(), queue);
            returned.retire(Fast).unwrap();
            write("PASS copy lifecycle and physical return\n");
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
