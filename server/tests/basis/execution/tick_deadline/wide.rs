//! Maximum source group, exact rollback and the original local Turn supply.

use core::{num::NonZeroUsize, time::Duration};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::{
    basis::{
        sign::{Tick, WaitOutcome, WaitResult},
        unit::End,
    },
    cross::{
        execution::Error,
        park::{self as execution, DeadlineError, DeadlineProgress, WaitSet, WaitSource},
    },
    metal::{
        interrupt::treaty::Reminder,
        platform::boot::treaty::write,
        sync::treaty::{TurnAcquireError, turn_capacity},
    },
};

use super::LocalSign;

const COUNT: usize = 32;
const RETURNED: u64 = 99;
static SET: WaitSet<1, COUNT> = WaitSet::new();
static TICKS: [Tick<1>; COUNT] = [const { Tick::new() }; COUNT];
static EMPTY: Tick<0> = Tick::new();

fn sources() -> [WaitSource<'static>; COUNT + 1] {
    core::array::from_fn(|index| WaitSource::Tick(&TICKS[index % COUNT]))
}

fn full(current: &mut Current) -> u64 {
    let mut sources = sources();
    let original = current.occupancy().unwrap();
    let (clock, sign) = super::super::tick_sources();
    let deadline = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();

    assert_eq!(
        unsafe { current.wait_any(&SET, &sources) },
        Err(Error::Capacity)
    );
    sources[COUNT - 1] = WaitSource::Tick(&TICKS[0]);
    assert_eq!(
        unsafe { current.wait_any(&SET, &sources[..COUNT]) },
        Err(Error::State)
    );
    // The last source refuses after the other 31 reserve their real slots.
    // The same Tock and every original Tick must be reusable immediately.
    sources[COUNT - 1] = WaitSource::Tick(&EMPTY);
    assert_eq!(
        unsafe { current.wait_any_until(&SET, &sources[..COUNT], sign, deadline) },
        Err(Error::Capacity)
    );
    assert_eq!(current.occupancy(), Ok(original));

    sources[COUNT - 1] = WaitSource::Tick(&TICKS[COUNT - 1]);
    assert_eq!(
        unsafe { current.wait_any(&SET, &sources[..COUNT]) },
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(31),
        })
    );
    assert_ne!(current.occupancy(), Ok(original));
    assert_eq!(TICKS[COUNT - 1].lower(), Ok(true));

    // All 32 registrations must have retired before this finite re-arm.
    let deadline = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        unsafe { current.wait_any_until(&SET, &sources[..COUNT], sign, deadline) },
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(0),
        })
    );
    assert_eq!(TICKS[0].lower(), Ok(true));
    RETURNED
}

fn limited(current: &mut Current) -> u64 {
    let sources = sources();
    let original = current.occupancy().unwrap();
    let (clock, sign) = super::super::tick_sources();
    let deadline = clock
        .sample()
        .unwrap()
        .after(Duration::from_secs(60))
        .unwrap();
    assert_eq!(
        unsafe { current.wait_any_until(&SET, &sources[..COUNT], sign, deadline) },
        Err(Error::Acquire(TurnAcquireError::Capacity))
    );
    assert_eq!(current.occupancy(), Ok(original));
    TICKS[0].raise().unwrap();
    assert_eq!(
        unsafe { current.wait_any_until(&SET, &sources[..1], sign, deadline) },
        Ok(WaitResult {
            outcome: WaitOutcome::Event,
            source: Some(0),
        })
    );
    assert_eq!(TICKS[0].lower(), Ok(true));
    assert_eq!(current.occupancy(), Ok(original));
    RETURNED
}

pub(in super::super) fn service<T: Reminder>(
    runtime: &Resident,
    sign: &'static LocalSign,
    timer: &mut T,
) -> Result<DeadlineProgress, DeadlineError<T::Failure>> {
    unsafe {
        execution::service_wait_deadlines(
            &runtime.units,
            &runtime.room,
            &runtime.dispatchers,
            &SET,
            sign,
            timer,
            NonZeroUsize::new(COUNT).unwrap(),
        )
    }
}

#[inline(never)]
pub(super) fn check<T>(
    runtime: &'static Resident,
    timer: &mut T,
    mut service: impl FnMut(&mut T) -> DeadlineProgress,
) {
    let (units, room, dispatchers) = (&runtime.units, &runtime.room, &runtime.dispatchers);
    let entry: fn(&mut Current) -> u64 = match turn_capacity() {
        Some(36) => full,
        Some(16) => limited,
        other => panic!("unexpected Wait fixture Turn supply: {other:?}"),
    };
    let full_supply = turn_capacity() == Some(36);
    let unit = unsafe { limen_server::cross::founding::create(units, entry) }.unwrap();
    let admission = admission::submit(units, room, unit).unwrap();
    let enter = || occupancy_entry::enter(units, room, dispatchers, runtime.terminal).unwrap();
    let vacate = |original| occupancy_leave::vacate(units, room, dispatchers, original).unwrap();
    let mut original = enter().unwrap();
    assert_eq!(original.unit(), unit);
    assert_eq!(original.admission(), admission);
    if full_supply {
        TICKS[COUNT - 1].raise().unwrap();
        // Visit the entire roster while Room still owes the exact Vacate.
        // Selecting the last source does not consume the native receipt
        // or return the continuation to the Ready queue.
        let step =
            || execution::service_waits(units, room, dispatchers, &SET, NonZeroUsize::MIN).unwrap();
        for _ in 0..COUNT {
            assert_eq!(step().settled, 0);
        }
        assert_eq!(dispatchers.pending_leave(), Ok(Some(original)));
        vacate(original);
        assert_eq!(enter(), None);

        // The winning Tock has been chosen but its remaining sources must
        // each retire under their owner. One unit of work cannot do that.
        let first = step();
        assert_eq!(first.settled, 0);
        assert!(first.recheck);
        assert_eq!(enter(), None);
        let mut settled = 0;
        for _ in 0..2 * COUNT {
            settled += step().settled;
        }
        assert_eq!(settled, 1);

        let second = enter().unwrap();
        assert_eq!(second.unit(), unit);
        assert_eq!(second.admission(), admission);
        assert_ne!(second, original);
        vacate(second);
        assert_eq!(enter(), None);
        TICKS[0].raise().unwrap();
        // The event is visible before programming the original comparator.
        // One complete source pass consumes the deadline and every loser.
        assert_eq!(service(timer), DeadlineProgress::Idle);
        original = enter().unwrap();
        assert_eq!(original.unit(), unit);
        assert_eq!(original.admission(), admission);
        assert_ne!(original, second);
        vacate(original);
    } else {
        vacate(original);
    }
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(units.reap(unit), Ok(End::Returned { value: RETURNED }));
    assert_eq!(enter(), None);
    assert_eq!(service(timer), DeadlineProgress::Idle);
    write(if full_supply {
        "PASS sign-wide-wait sources=32 rollback=31 winner=31 finite-rearm=1 cleanup=32 original-leave-retained=1 loser-blocks-ready=1\n"
    } else {
        "PASS sign-wide-wait sources=32 turn-supply-rejected=1 original-occupancy=1 retry=1\n"
    });
}
