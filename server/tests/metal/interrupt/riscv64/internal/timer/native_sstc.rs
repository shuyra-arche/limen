//! Direct STIMECMP access granted by the QEMU/OpenSBI supervisor handoff.
use core::time::Duration;
use limen_server::metal::interrupt::treaty::{AbsoluteTimer, TimerEffect};
use limen_server::metal::platform::boot::treaty as boot_diagnostic;
use limen_server::{
    entry::boot::Boot,
    metal::{
        chrono::riscv64::{counter::Counter, description::RiscvTimebase},
        interrupt::riscv64::internal::{
            supervisor::Reception,
            timer::{Failure, State, Timer},
        },
        processor::description::riscv64::isa::RiscvIsa,
    },
};

#[path = "../../../../chrono/observation.rs"]
mod clock;
#[path = "../../../timer.rs"]
mod consumer;

#[path = "reception.rs"]
mod reception;

pub(super) fn check(boot: &Boot<'_>, local: &mut Reception) {
    let hart = boot.processor() as u64;
    let cpus = boot.riscv_cpus();
    let cpu = cpus.cpu(hart).unwrap();
    let isa = RiscvIsa::describe(&cpu).unwrap().unwrap();
    let tree = boot.device_tree_description().unwrap();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let counter = unsafe { Counter::admit::<guest::CounterRegister>(timebase, hart) }.unwrap();
    let source = counter.clock();
    clock::observe(source);
    let mut timer = unsafe { Timer::admit_sstc(&cpu, isa, &counter, local) }.unwrap();
    assert!(matches!(timer.state(), State::Inherited(Some(_))));
    let limit = source.sample().unwrap().count() + source.frequency().get();
    loop {
        let result = if timer.pending_effect().unwrap() == Some(TimerEffect::Clearing) {
            timer.confirm_effect()
        } else {
            unsafe { timer.clear() }
        };
        match result {
            Err(Failure::Busy) if source.sample().unwrap().count() < limit => continue,
            result => result.unwrap(),
        }
        break;
    }
    reception::install();
    assert_eq!(timer.arm_at(source.deadline(0)), Err(Failure::Range));
    for _ in 0..2 {
        let now = source.sample().unwrap().count();
        let limit = now + source.frequency().get() * 2;
        consumer::arm(source, &mut timer, Duration::from_secs(2));
        assert_eq!(timer.due(), Ok(false));
        consumer::advance(source, &mut timer, Duration::from_millis(50));
        reception::receive(&mut timer, limit);
        assert_eq!(timer.pending_effect(), Ok(Some(TimerEffect::Clearing)));
        assert_eq!(timer.arm_at(source.deadline(limit)), Err(Failure::Busy));
        loop {
            match unsafe { consumer::stop(&mut timer) } {
                Err(Failure::Busy) if source.sample().unwrap().count() < limit => continue,
                result => result.unwrap(),
            }
            break;
        }
        assert_eq!(timer.state(), State::Idle);
        assert_eq!(timer.pending(), Ok(false));
    }
    boot_diagnostic::write("PASS sstc armed=2 irq=2 deferred=2 shut=2\n");
}
