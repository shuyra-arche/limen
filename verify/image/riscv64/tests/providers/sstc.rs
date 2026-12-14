//! Observe real stimecmp accesses through the provider fixed at admission.

use core::{
    hint::spin_loop,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use limen_server::entry::boot::Boot;
use metal::{
    chrono::treaty::Clock,
    interrupt::treaty::{
        AbsoluteTimer, StopTimer,
        reception::{supervisor::Reception, timer::SstcRegisters},
    },
    processor::description::riscv64::isa::RiscvIsa,
};
use metal_platform::qemu::riscv64::SstcRegisters as Native;
use metal_riscv64::{
    chrono::{counter::Counter, description::RiscvTimebase},
    interrupt::timer::{Failure, State, Timer},
};

pub struct Observed<const ID: usize>;

struct Accesses {
    reads: AtomicUsize,
    writes: AtomicUsize,
}

static ACCESSES: [Accesses; 2] = [const {
    Accesses {
        reads: AtomicUsize::new(0),
        writes: AtomicUsize::new(0),
    }
}; 2];

pub fn snapshot(id: usize) -> (usize, usize) {
    (
        ACCESSES[id].reads.load(Relaxed),
        ACCESSES[id].writes.load(Relaxed),
    )
}

fn observed_read(id: usize, before: (usize, usize)) {
    let after = snapshot(id);
    assert!(
        after.0 > before.0,
        "the admitted provider must supply this observation"
    );
    assert_eq!(
        after.1, before.1,
        "observation must not reprogram the comparator"
    );
}

fn observed_write(id: usize, before: (usize, usize)) {
    let after = snapshot(id);
    assert!(
        after.0 > before.0,
        "readback must use the original provider"
    );
    assert_eq!(
        after.1,
        before.1 + 1,
        "one admitted write must not be reissued"
    );
}

// Both types delegate to the same actual hart and register. Neither fabricates
// a readback value nor duplicates the Timer's original reception lease.
unsafe impl<const ID: usize> SstcRegisters for Observed<ID> {
    unsafe fn comparison() -> u64 {
        let actual = unsafe { Native::comparison() };
        ACCESSES[ID].reads.fetch_add(1, Relaxed);
        actual
    }
    unsafe fn set_comparison(count: u64) {
        unsafe { Native::set_comparison(count) };
        ACCESSES[ID].writes.fetch_add(1, Relaxed);
        assert_eq!(unsafe { Native::comparison() }, count);
    }
}

pub fn check_providers(boot: &Boot<'_>, line: &mut Reception) {
    check::<0>(boot, line);
    let first = snapshot(0);
    assert_eq!(snapshot(1), (0, 0));
    // The first Timer has settled and returned its exclusive line. The second
    // has the same non-generic type, with a different binding made at admission.
    check::<1>(boot, line);
    assert_eq!(snapshot(0), first);
}

fn check<const ID: usize>(boot: &Boot<'_>, line: &mut Reception) {
    let hart = boot.processor() as u64;
    let cpus = boot.riscv_cpus();
    let cpu = cpus.cpu(hart).unwrap();
    let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
    let tree = boot.device_tree_description().unwrap();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let counter = unsafe { Counter::admit::<guest::CounterRegister>(timebase, hart) }.unwrap();
    let clock = counter.clock();

    if ID == 0 {
        let untouched = [snapshot(0), snapshot(1)];
        assert_eq!(untouched, [(0, 0); 2]);
        // Use the other real CPU and its matching ISA description. Neither
        // belongs to this counter or exclusive local line, so rejection must
        // precede the first comparator access, even an inherited read.
        let other = cpus.cpu(hart ^ 1).unwrap();
        let other_isa = RiscvIsa::describe(&other).unwrap().unwrap();
        assert!(matches!(
            unsafe { Timer::admit_sstc::<Observed<0>>(&other, other_isa, &counter, line) },
            Err(Failure::Scope)
        ));
        assert_eq!([snapshot(0), snapshot(1)], untouched);

        // No direct comparator owner is live. SBI TIME now owns the same
        // original line exclusively, and returns it only after actual clear.
        // The firmware may program the physical timer through its own path;
        // Timer must not invoke either selected Sstc provider to do so.
        {
            let service = boot.sbi_services().timer().unwrap().expect("SBI TIME");
            let mut firmware = unsafe { Timer::admit_sbi(&counter, service, line) }.unwrap();
            assert_eq!(firmware.state(), State::Inherited(None));
            clear(&mut firmware, clock);
            assert_eq!(firmware.state(), State::Idle);
            assert_eq!(firmware.pending_effect().unwrap(), None);
            assert!(firmware.confirmed_deadline().unwrap().is_none());
        }
        assert_eq!([snapshot(0), snapshot(1)], untouched);
    }

    let before = snapshot(ID);
    let mut timer: Timer<'_> =
        unsafe { Timer::admit_sstc::<Observed<ID>>(&cpu, isa, &counter, line) }.unwrap();
    assert!(matches!(timer.state(), State::Inherited(Some(_))));
    observed_read(ID, before);

    let before = snapshot(ID);
    clear(&mut timer, clock);
    observed_write(ID, before);

    let now = clock.sample().unwrap().count();
    let later = clock.deadline(now + clock.frequency().get() * 30);
    let earlier = clock.deadline(now + clock.frequency().get() * 20);
    // The same hart, timebase, rate and count still belong to a different
    // admission. Refusal must precede any comparator access.
    let other = unsafe { Counter::admit::<guest::CounterRegister>(timebase, hart) }.unwrap();
    let foreign = other.clock().deadline(clock.count_for(earlier).unwrap());
    let before = snapshot(ID);
    assert_eq!(timer.arm_at(foreign), Err(Failure::Scope));
    assert_eq!(timer.state(), State::Idle);
    assert_eq!(snapshot(ID), before);
    timer.arm_at(later).unwrap();
    observed_write(ID, before);

    let before = snapshot(ID);
    assert_eq!(
        clock.count_for(timer.coverage().unwrap()),
        clock.count_for(later)
    );
    observed_read(ID, before);

    let before = snapshot(ID);
    assert_eq!(timer.advance_deadline(foreign), Err(Failure::Scope));
    assert_eq!(unsafe { timer.rearm(foreign) }, Err(Failure::Scope));
    assert_eq!(timer.state(), State::Armed(clock.count_for(later).unwrap()));
    assert_eq!(snapshot(ID), before);
    timer.advance_deadline(earlier).unwrap();
    observed_write(ID, before);

    let before = snapshot(ID);
    assert_eq!(
        clock.count_for(timer.coverage().unwrap()),
        clock.count_for(earlier)
    );
    observed_read(ID, before);

    let before = snapshot(ID);
    clear(&mut timer, clock);
    observed_write(ID, before);
    assert_eq!(timer.state(), State::Idle);
    assert_eq!(timer.pending_effect().unwrap(), None);
    assert!(timer.confirmed_deadline().unwrap().is_none());
}

fn clear(timer: &mut Timer<'_>, clock: &Clock) {
    let until = clock.sample().unwrap().count() + clock.frequency().get();
    loop {
        // No business obligation was installed for these private comparisons.
        // The same owner retains and confirms any pending native clear.
        match unsafe { timer.clear() } {
            Err(Failure::Busy) if clock.sample().unwrap().count() < until => spin_loop(),
            result => {
                result.unwrap();
                break;
            }
        }
    }
}
