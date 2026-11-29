use core::{
    hint::spin_loop,
    sync::atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use guest::{Boot, bench};
use limen_server::metal::chrono::treaty::Clock;

mod alternating;
mod contention;
mod startup;

const PROCESSORS: usize = crate::PLATFORM.processors as usize;
const PEERS: usize = PROCESSORS - 1;
const WARMUP: usize = 512;
const ITERATIONS: usize = 4096;
const SAMPLES: usize = 9;

#[derive(Clone, Copy)]
enum Mode {
    Contention(contention::Lock),
    Alternating(alternating::Work),
}

const MODES: [Mode; 5] = [
    Mode::Contention(contention::Lock::Leaf),
    Mode::Contention(contention::Lock::Turn),
    Mode::Alternating(alternating::Work::Atomic),
    Mode::Alternating(alternating::Work::Locked(contention::Lock::Leaf)),
    Mode::Alternating(alternating::Work::Locked(contention::Lock::Turn)),
];

impl Mode {
    fn name(self) -> &'static str {
        match self {
            Self::Contention(lock) => lock.name(),
            Self::Alternating(work) => work.name(),
        }
    }

    fn participants(self) -> usize {
        match self {
            Self::Contention(_) => PROCESSORS,
            Self::Alternating(_) => 2,
        }
    }

    fn reset(self) {
        match self {
            Self::Contention(lock) => lock.reset(),
            Self::Alternating(work) => work.reset(),
        }
    }

    fn run(self, slot: usize, iterations: usize) {
        match self {
            Self::Contention(lock) => lock.run(iterations),
            Self::Alternating(work) => work.run(slot, iterations),
        }
    }

    fn verify(self, iterations: usize) {
        match self {
            Self::Contention(lock) => lock.verify(iterations * PROCESSORS),
            Self::Alternating(work) => work.verify(iterations),
        }
    }
}

struct Batch {
    closing: AtomicBool,
    epoch: AtomicUsize,
    gate: AtomicUsize,
    mode: AtomicUsize,
    iterations: AtomicUsize,
    ready: [AtomicUsize; PEERS],
    done: [AtomicUsize; PEERS],
}

static BATCH: Batch = Batch {
    closing: AtomicBool::new(false),
    epoch: AtomicUsize::new(0),
    gate: AtomicUsize::new(0),
    mode: AtomicUsize::new(0),
    iterations: AtomicUsize::new(0),
    ready: [const { AtomicUsize::new(0) }; PEERS],
    done: [const { AtomicUsize::new(0) }; PEERS],
};

fn wait(signal: &AtomicUsize, expected: usize) {
    while signal.load(Acquire) != expected {
        spin_loop();
    }
}

impl Batch {
    fn minor(&self, slot: usize) -> ! {
        let mut previous = 0;
        loop {
            let epoch = previous + 1;
            wait(&self.epoch, epoch);
            if self.closing.load(Relaxed) {
                // Retire the workload before reporting: no batch state,
                // lock acquisition or protected value is used again.
                self.done[slot - 1].store(epoch, Release);
                loop {
                    spin_loop();
                }
            }
            let mode = MODES[self.mode.load(Relaxed)];
            let iterations = self.iterations.load(Relaxed);
            if slot >= mode.participants() {
                // Inactive processors acknowledge before timing begins.
                self.done[slot - 1].store(epoch, Release);
                self.ready[slot - 1].store(epoch, Release);
            } else {
                self.ready[slot - 1].store(epoch, Release);
                wait(&self.gate, epoch);
                mode.run(slot, iterations);
                // No lock acquisition or protected value survives this receipt.
                self.done[slot - 1].store(epoch, Release);
            }
            previous = epoch;
        }
    }

    fn run(&self, clock: &Clock, index: usize, iterations: usize, timed: bool) -> u64 {
        let mode = MODES[index];
        // Every previous participant is settled before publishing a new batch.
        mode.reset();
        let epoch = self.epoch.load(Relaxed) + 1;
        self.mode.store(index, Relaxed);
        self.iterations.store(iterations, Relaxed);
        self.epoch.store(epoch, Release);
        for ready in &self.ready {
            wait(ready, epoch);
        }

        let work = || {
            self.gate.store(epoch, Release);
            mode.run(0, iterations);
            for done in &self.done {
                wait(done, epoch);
            }
        };
        let elapsed = if timed {
            bench::measure(clock, work)
        } else {
            work();
            0
        };
        mode.verify(iterations);
        elapsed
    }

    fn finish(&self) {
        let epoch = self.epoch.load(Relaxed) + 1;
        self.closing.store(true, Relaxed);
        self.epoch.store(epoch, Release);
        for done in &self.done {
            wait(done, epoch);
        }
    }
}

pub fn check(boot: &Boot<'_>, clock: &Clock, processors: [usize; PROCESSORS]) {
    startup::launch(boot, processors);

    let mut samples = [[0_u64; SAMPLES]; MODES.len()];
    for (index, elapsed) in samples.iter_mut().enumerate() {
        BATCH.run(clock, index, WARMUP, false);
        for sample in elapsed {
            *sample = BATCH.run(clock, index, ITERATIONS, true);
        }
    }
    let series: [bench::Series<'_>; MODES.len()] = core::array::from_fn(|index| {
        let mode = MODES[index];
        let participants = mode.participants();
        bench::Series {
            name: mode.name(),
            participants,
            warmup_iterations: WARMUP * participants,
            iterations: ITERATIONS * participants,
            elapsed_ns: &samples[index],
        }
    });
    BATCH.finish();
    bench::report(clock, &series);
}
