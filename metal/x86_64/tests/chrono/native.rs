//! Actual x86 Linux register exercise under single-CPU thread affinity.
use super::{Clock, CounterRead, Failure, Invariant, TscDescription};
use crate::chrono::Tsc;
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use metal::processor::treaty::ProcessorId;

struct Observed<const N: usize>;
static READS: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
static LAST: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

// Retain the exact serialized native count and the selected delegate.
unsafe impl<const N: usize> CounterRead for Observed<N> {
    unsafe fn read() -> u64 {
        let count = unsafe { Tsc::read() };
        LAST[N].store(count, Relaxed);
        READS[N].fetch_add(1, Relaxed);
        count
    }
}

fn pinned_processor() -> ProcessorId {
    let status = std::fs::read_to_string("/proc/thread-self/status").unwrap();
    let cpu = status
        .lines()
        .find_map(|line| line.strip_prefix("Cpus_allowed_list:"))
        .unwrap()
        .trim()
        .parse()
        .expect("use taskset with one eligible CPU");
    ProcessorId::new(cpu)
}

#[test]
#[ignore = "requires single-CPU affinity, permitted RDTSC and an enumerated invariant TSC rate"]
fn pinned_native_tsc_providers() {
    let cpu = pinned_processor();
    let facts = TscDescription::read_on(cpu);
    let rate = facts.frequency().expect("qualified native rate");
    // Linux affinity supplies the execution scope. No ordinary Limen entry
    // exists on Host, so it must still reject normal admission.
    assert!(matches!(
        unsafe { super::Tsc::admit::<Observed<0>>(facts) },
        Err(Failure::Context)
    ));
    let first = unsafe { Clock::from_register::<Invariant<Observed<0>>>(cpu, &facts) }.unwrap();
    let second = unsafe { Clock::from_register::<Invariant<Observed<1>>>(cpu, &facts) }.unwrap();
    assert_eq!([first.frequency(), second.frequency()], [rate; 2]);
    assert_eq!(READS.each_ref().map(|n| n.load(Relaxed)), [0, 0]);
    let clocks = [&first, &second];
    let mut previous = None;
    for step in 0..64 {
        let index = step % 2;
        let clock = clocks[index];
        let other = clocks[1 - index];
        let sample = unsafe { clock.sample_at(cpu) }.unwrap();
        assert_eq!(sample.count(), LAST[index].load(Relaxed));
        assert_eq!(READS[index].load(Relaxed), step / 2 + 1);
        assert_eq!(READS[1 - index].load(Relaxed), (step + 1) / 2);
        assert_eq!(other.count_for(clock.deadline(sample.count())), None);
        if let Some(earlier) = previous {
            assert_eq!(sample.elapsed_since(earlier), None);
            assert!(sample.count() >= earlier.count());
        }
        previous = Some(sample);
    }
    assert_eq!(pinned_processor(), cpu);
    std::println!("cpu={} rate={} Hz serialized reads=32+32", cpu.get(), rate);
}

// Only worker threads change their own affinity. Both die with their clocks.
#[test]
#[ignore = "requires two eligible Linux CPUs with synchronized invariant TSCs"]
fn paired_native_tsc_handoffs() {
    use std::{sync::mpsc::sync_channel, thread};

    // x86-64 Linux cpu_set_t. A larger kernel mask fails explicitly.
    type Mask = [u64; 16];
    unsafe extern "C" {
        fn sched_getaffinity(pid: i32, size: usize, mask: *mut Mask) -> i32;
        fn sched_setaffinity(pid: i32, size: usize, mask: *const Mask) -> i32;
    }
    let mut allowed = [0; 16];
    assert_eq!(
        unsafe { sched_getaffinity(0, size_of::<Mask>(), &mut allowed) },
        0
    );
    let mut cpus = (0..1024).filter(|i| allowed[i / 64] & (1 << (i % 64)) != 0);
    let first = cpus.next().unwrap();
    let last = cpus.next_back().expect("two CPUs required");

    // Serialize native observations by rendezvous. Exchange only the raw
    // count and nominal rate, keeping both Clocks on their own processors.
    let (send, receive) = sync_channel(0);
    let (reply, returned) = sync_channel(0);
    thread::scope(|scope| {
        for (index, tx, rx) in [(first, send, returned), (last, reply, receive)] {
            scope.spawn(move || {
                let mut mask = [0; 16];
                mask[index / 64] = 1 << (index % 64);
                assert_eq!(unsafe { sched_setaffinity(0, size_of::<Mask>(), &mask) }, 0);
                let cpu = pinned_processor();
                assert_eq!(cpu.get(), index);
                let facts = TscDescription::read_on(cpu);
                let clock = unsafe { Clock::from_register::<Invariant<Tsc>>(cpu, &facts) }.unwrap();
                let sample = || unsafe { clock.sample_at(cpu) }.unwrap().count();
                let observe = |(rate, previous)| {
                    assert_eq!(clock.frequency(), rate);
                    let count = sample();
                    assert!(count >= previous, "TSC regressed on CPU {index}");
                    count
                };
                let mut count = sample();
                for _ in 0..1024 {
                    if index == first {
                        tx.send((clock.frequency(), count)).unwrap();
                        count = observe(rx.recv().unwrap());
                    } else {
                        count = observe(rx.recv().unwrap());
                        tx.send((clock.frequency(), count)).unwrap();
                    }
                }
                assert_eq!(pinned_processor(), cpu);
            });
        }
    });
    std::println!("CPUs {first} and {last}, 2048 ordered TSC handoffs");
}
