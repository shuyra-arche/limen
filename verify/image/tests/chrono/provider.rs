//! Record the selected counter provider without changing its native facts.

use core::{
    marker::PhantomData,
    sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed},
};
use metal::chrono::{CounterFrequency, CounterRead};

pub struct Observed<R, const ID: usize>(PhantomData<R>);

struct Accesses {
    reads: AtomicUsize,
    count: AtomicU64,
    frequency_reads: AtomicUsize,
    hertz: AtomicU64,
}

static ACCESSES: [Accesses; 2] = [const {
    Accesses {
        reads: AtomicUsize::new(0),
        count: AtomicU64::new(0),
        frequency_reads: AtomicUsize::new(0),
        hertz: AtomicU64::new(0),
    }
}; 2];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Snapshot {
    pub reads: usize,
    pub count: u64,
    pub frequency_reads: usize,
    pub hertz: u64,
}

pub fn snapshot(id: usize) -> Snapshot {
    let accesses = &ACCESSES[id];
    Snapshot {
        reads: accesses.reads.load(Relaxed),
        count: accesses.count.load(Relaxed),
        frequency_reads: accesses.frequency_reads.load(Relaxed),
        hertz: accesses.hertz.load(Relaxed),
    }
}

// Each image supplies its actual native delegate. The two witnesses preserve
// its ordering, count and rate; only the selected major updates these records.
unsafe impl<R: CounterRead, const ID: usize> CounterRead for Observed<R, ID> {
    unsafe fn read() -> u64 {
        let actual = unsafe { R::read() };
        ACCESSES[ID].reads.fetch_add(1, Relaxed);
        ACCESSES[ID].count.store(actual, Relaxed);
        actual
    }
}

unsafe impl<R: CounterFrequency, const ID: usize> CounterFrequency for Observed<R, ID> {
    unsafe fn frequency() -> u64 {
        let actual = unsafe { R::frequency() };
        ACCESSES[ID].frequency_reads.fetch_add(1, Relaxed);
        ACCESSES[ID].hertz.store(actual, Relaxed);
        actual
    }
}
