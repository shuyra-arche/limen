//! Compare actual prepaid FIFO operations and complete inline delivery.
use core::{fmt::Write, hint::black_box, mem::size_of};

use guest::{Boot, bench};
use limen_server::{
    CopyCostOwner,
    basis::{
        cage::{self, CageOwner, CageStorage, ObjectSlot},
        copy::{
            CloseProgress, CopyWaits, Limits, PayloadSlot, Permit, PullOutcome, PullSlot, QueueId,
            ReservationId,
        },
        pend::{HoldingAccess, HoldingSlot, RootSupply},
    },
    cross::copy::Queue,
    metal::{chrono::treaty::Clock, platform::boot::treaty::console, sync::treaty::TurnMode::Slow},
};
use limen_treaty::model::ByteLength;

use super::{pend_material, queue_material};

const CAPACITY: usize = 32;
const LENGTH: usize = 8;
const WARMUP: usize = 256;
const ITERATIONS: usize = 2048;
const SAMPLES: usize = 9;
const PAGE: u64 = 4096;

static QUEUE: Queue<CAPACITY> = Queue::new();
static HOME: CageStorage = CageStorage::new();
static OBJECT: ObjectSlot<CopyCostOwner<CAPACITY>> = ObjectSlot::new();
static ROOT: HoldingSlot<Permit> = HoldingSlot::new();
static TARGET: CageStorage = CageStorage::new();
static REQUEST: PullSlot = PullSlot::new();

#[cfg(target_os = "uefi")]
static WINDOW: super::window::Window<4> = super::window::Window::new();

#[cfg(target_os = "uefi")]
pub fn prepare_uefi() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

fn samples(clock: &Clock, mut pair: impl FnMut()) -> [u64; SAMPLES] {
    for _ in 0..WARMUP {
        pair();
    }
    core::array::from_fn(|_| {
        bench::measure(clock, || {
            for _ in 0..ITERATIONS {
                pair();
            }
        })
    })
}

fn reserve(id: QueueId, permit: HoldingAccess<Permit>) -> ReservationId {
    QUEUE.reserve(id, permit, LENGTH, Slow).unwrap()
}

fn cancel(permit: HoldingAccess<Permit>, reservation: ReservationId) {
    QUEUE.cancel(black_box(reservation), permit).unwrap();
}

fn fill(
    held: &mut [Option<ReservationId>],
    count: usize,
    id: QueueId,
    permit: HoldingAccess<Permit>,
) {
    for position in held.iter_mut().take(count) {
        assert!(position.is_none());
        *position = Some(reserve(id, permit));
    }
}

fn clear(held: &mut [Option<ReservationId>], permit: HoldingAccess<Permit>) {
    for position in held {
        if let Some(reservation) = position.take() {
            cancel(permit, reservation);
        }
    }
}

fn close_cage(cage: &CageOwner) {
    cage.begin_close().unwrap();
    for _ in 0..32 {
        if cage.advance_close(Slow).unwrap() == cage::CloseProgress::Retired {
            return;
        }
    }
    panic!("original benchmark Cage did not retire");
}

fn report_layout() {
    let mut output = console().expect("benchmark layout channel");
    for (name, bytes) in [
        ("CopyQueue<1>", size_of::<Queue<1>>()),
        ("CopyQueue<2>", size_of::<Queue<2>>()),
        ("CopyQueue<32>", size_of::<Queue<32>>()),
        ("PullSlot", size_of::<PullSlot>()),
        ("PayloadSlot", size_of::<PayloadSlot>()),
        ("CopyWaits<1>", size_of::<CopyWaits<1>>()),
    ] {
        writeln!(output, "layout,{name},bytes={bytes}").unwrap();
    }
}

pub fn measure(boot: &Boot<'_>, clock: &Clock) {
    // Reuse the already checked native private RAM fixture, not a mock grant.
    #[cfg(target_arch = "riscv64")]
    let entire = super::memory::extent(0x8440_0000, 0x8440_0000 + 4 * PAGE);
    #[cfg(target_os = "uefi")]
    let entire = WINDOW.inspect(boot);
    let split = entire.start().advance(ByteLength::new(2 * PAGE)).unwrap();
    let (edges, records) = entire.split(split).unwrap();
    unsafe {
        let edges = pend_material::prepare(boot, edges);
        queue_material::prepare(boot, records, edges);
    }

    let home = HOME.create().unwrap();
    let (owner, permit) = limen_server::copy_cost_publish(
        QUEUE
            .create(Limits {
                message_bytes: LENGTH,
                queued_bytes: CAPACITY * LENGTH,
            })
            .unwrap(),
        home.directory(),
        &OBJECT,
        RootSupply::new(queue_material::supply(), &ROOT),
    );
    let id = owner.id();

    let mut held = [None; CAPACITY - 1];
    let tail = [0, 7, CAPACITY - 1].map(|count| {
        fill(&mut held, count, id, permit);
        let elapsed = samples(clock, || {
            cancel(permit, reserve(id, permit));
        });
        clear(&mut held, permit);
        elapsed
    });

    // At a fixed 31 occupied positions, cancel the selected original rank
    // and reserve a new tail. Rotate only the suffix starting at that rank:
    // its first position remains the requested head/middle/tail each round.
    let rotating = [0, 15, CAPACITY - 2].map(|rank| {
        fill(&mut held, CAPACITY - 1, id, permit);
        let mut cursor = rank;
        let elapsed = samples(clock, || {
            let original = held[cursor].take().unwrap();
            cancel(permit, original);
            held[cursor] = Some(reserve(id, permit));
            cursor += 1;
            if cursor == CAPACITY - 1 {
                cursor = rank;
            }
        });
        clear(&mut held, permit);
        elapsed
    });

    // Measure a complete repeatable exchange, including both receipt
    // reservations, result verification and forgetting. The queue starts
    // empty in every iteration; no setup is mislabeled as Claim-only cost.
    let receiver = TARGET.create().unwrap();
    let inline = samples(clock, || {
        let reservation = reserve(id, permit);
        let message = QUEUE
            .publish(reservation, permit, black_box(b"abcdefgh"), Slow)
            .unwrap();
        let receive = receiver.reserve_bytes(id, LENGTH).unwrap();
        let key = QUEUE
            .claim(id, permit, &receiver, receive, &REQUEST, Slow)
            .unwrap();
        assert!(matches!(
            QUEUE.receive(key, Slow).unwrap(),
            PullOutcome::Delivered(receipt) if receipt.message == message && receipt.length == LENGTH
        ));
        assert_eq!(
            receiver
                .receipts()
                .bytes_result(receive)
                .unwrap()
                .unwrap()
                .as_slice(),
            b"abcdefgh"
        );
        key.forget().unwrap();
        receiver.receipts().forget(receive).unwrap();
    });

    // All physical material and logical authority are settled outside
    // measurement, before the runner accepts a completion verdict.
    close_cage(&receiver);
    QUEUE.delete(id, permit, Slow).unwrap();
    assert_eq!(QUEUE.advance_close(id, Slow), Ok(CloseProgress::Retired));
    permit.release().unwrap();
    queue_material::reclaim(owner.publication(), permit.pend_id(), Slow);
    close_cage(&home);
    let returned = OBJECT.returned().unwrap().unwrap();
    assert_eq!(returned.take().unwrap().id(), id);
    returned.retire(Slow).unwrap();
    queue_material::finish();
    pend_material::finish();

    let elapsed = [
        tail[0],
        tail[1],
        tail[2],
        rotating[0],
        rotating[1],
        rotating[2],
        inline,
    ];
    let names = [
        "reserve-cancel-0",
        "reserve-cancel-7",
        "reserve-cancel-31",
        "cancel-reserve-head-31",
        "cancel-reserve-middle-31",
        "cancel-reserve-tail-31",
        "inline-exchange",
    ];
    let series = core::array::from_fn::<_, 7, _>(|index| bench::Series {
        name: names[index],
        participants: 1,
        warmup_iterations: WARMUP,
        iterations: ITERATIONS,
        elapsed_ns: &elapsed[index],
    });
    report_layout();
    bench::report(clock, &series);
}
