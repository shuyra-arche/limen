use metal::boot::treaty as boot_diagnostic;
use metal::interrupt::treaty::{
    AbsoluteTimer, ClaimConfirmation, Completion, HardwareClaim, TimerEffect,
};

#[path = "../../claim.rs"]
mod claim_consumer;
#[path = "../../completion.rs"]
mod consumer;

use metal::model::InternalAddress;
use {
    limen_server::entry::boot::Boot,
    metal::{
        interrupt::treaty::reception::{
            Barrier,
            supervisor::{Error as ReceptionError, Reception, Supervisor},
        },
        memory::access::treaty::register::RegisterWindow,
    },
    metal_riscv64::{
        chrono::{counter::Counter, description::RiscvTimebase},
        interrupt::{
            aclint,
            aplic::{self, Domain, Mode, Source},
            timer::{self, State, Timer},
        },
    },
};

const INTERRUPT: usize = 1 << 63;
const TIMER: usize = INTERRUPT | 5;
const EXTERNAL: usize = INTERRUPT | 9;

#[path = "../window.rs"]
mod reception;
use reception::receive;

#[path = "../internal/timer/reception.rs"]
mod timer_reception;

fn timer_test(boot: &Boot<'_>, local: &mut Reception, wrong: &mut Reception) {
    let tree = boot.device_tree_description().expect("trusted RV64 DTB");
    let cpus = boot.riscv_cpus();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let description = aclint::Description::read(&tree, cpus, boot.processor() as u64)
        .unwrap()
        .expect("ACLINT machine timer");
    assert_eq!(description.clock_scope(), timebase.source());
    assert_eq!(description.counter().length().get(), 8);
    assert_eq!(description.comparator().length().get(), 8);
    assert_eq!(description.hart(), boot.processor() as u64);
    // The runner's exact machine configuration has ACLINT and disables Sstc.
    // OpenSBI owns the machine comparator; the guest never maps or writes it.
    let service = boot.sbi_services().timer().unwrap().expect("SBI TIME");
    assert!(unsafe { Counter::admit::<guest::CounterRegister>(timebase, u64::MAX) }.is_none());
    let counter =
        unsafe { Counter::admit::<guest::CounterRegister>(timebase, boot.processor() as u64) }
            .unwrap();
    assert!(matches!(
        unsafe { Timer::admit_sbi(&counter, service, wrong) },
        Err(timer::Failure::Scope)
    ));
    let mut timer = unsafe { Timer::admit_sbi(&counter, service, local) }.unwrap();
    let clock = counter.clock();
    assert_eq!(timer.state(), State::Inherited(None));
    assert_eq!(timer.arm_at(clock.deadline(1)), Err(timer::Failure::Busy));
    assert_eq!(
        unsafe { timer.rearm(clock.deadline(1)) },
        Err(timer::Failure::Busy)
    );
    assert_eq!(timer.due(), Err(timer::Failure::Busy));
    assert_eq!(timer.state(), State::Inherited(None));
    unsafe { timer.clear() }.unwrap();
    assert_eq!(timer.state(), State::Idle);
    assert!(!timer.pending().unwrap());
    let hertz = clock.frequency().get();
    let now = timer.counter().unwrap();
    let separate =
        unsafe { Counter::admit::<guest::CounterRegister>(timebase, boot.processor() as u64) }
            .unwrap();
    assert_eq!(
        timer.arm_at(separate.clock().deadline(now + hertz)),
        Err(timer::Failure::Scope)
    );
    assert_eq!(
        timer.arm_at(clock.deadline(now)),
        Err(timer::Failure::Range)
    );
    assert_eq!(
        timer.arm_at(clock.deadline(u64::MAX)),
        Err(timer::Failure::Range)
    );
    assert_eq!(
        unsafe { timer.rearm(clock.deadline(now + hertz)) },
        Err(timer::Failure::Busy)
    );
    assert_eq!(timer.state(), State::Idle);
    for round in 0..2 {
        let now = timer.counter().unwrap();
        let target = now.checked_add(hertz / 20).unwrap();
        let limit = now.checked_add(hertz).unwrap();
        if round == 0 {
            let later = limit.checked_add(hertz).unwrap();
            timer.arm_at(clock.deadline(later)).unwrap();
            assert_eq!(timer.state(), State::Armed(later));
            assert!(!timer.due().unwrap());
            assert!(matches!(
                timer.arm_at(clock.deadline(target)),
                Err(timer::Failure::Busy)
            ));
            assert_eq!(
                unsafe { timer.rearm(clock.deadline(now)) },
                Err(timer::Failure::Range)
            );
            assert_eq!(timer.state(), State::Armed(later));
        }
        if round == 0 {
            timer.advance_deadline(clock.deadline(target)).unwrap();
        } else {
            // The received first obligation is settled. The native replacement
            // also clears its pending bit without an intervening clear.
            unsafe { timer.rearm(clock.deadline(target)) }.unwrap();
        }
        assert!(timer.pending_effect().unwrap().is_none());
        assert_eq!(timer.state(), State::Armed(target));
        assert!(!timer.pending().unwrap());
        assert_eq!(unsafe { receive(limit) }, TIMER, "supervisor timer trap");
        assert!(timer.pending().unwrap());
        assert!(timer.due().unwrap());
    }
    unsafe { timer.clear() }.unwrap();
    assert_eq!(timer.state(), State::Idle);
    assert!(!timer.pending().unwrap());
    assert_eq!(timer.due(), Err(timer::Failure::Busy));
    unsafe { timer.clear() }.unwrap();
    assert_eq!(timer.state(), State::Idle);
    assert!(timer.pending_effect().unwrap().is_none());
    assert!(timer.confirm_effect().is_err());
    timer_reception::install();
    let now = timer.counter().unwrap();
    let target = now + hertz / 20;
    timer.arm_at(clock.deadline(target)).unwrap();
    timer_reception::receive(&mut timer, now + hertz);
    assert_eq!(timer.pending_effect(), Ok(Some(TimerEffect::Clearing)));
    assert_eq!(unsafe { timer.stop_due() }, Ok(()));
    assert_eq!(timer.state(), State::Idle);
    assert!(!timer.pending().unwrap());
    boot_diagnostic::write("PASS sbi-timer received=3 runtime=1 cleared=3 states=1 rejected=1\n");
}

fn uart_read(window: &mut RegisterWindow<'_>, register: usize) -> u8 {
    // The test owns the QEMU ns16550a byte register window during this step.
    unsafe { window.read_u8(register) }.unwrap()
}

fn uart_write(window: &mut RegisterWindow<'_>, register: usize, value: u8) {
    unsafe {
        window.write_u8(register, value).unwrap();
        core::arch::asm!("fence iorw, iorw", options(nostack));
    }
}

fn external_test(boot: &Boot<'_>, local: &mut Reception, wrong: &mut Reception) {
    let tree = boot.device_tree_description().unwrap();
    let cpus = boot.riscv_cpus();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    let description = aplic::Description::read(&tree, cpus, boot.processor() as u64)
        .unwrap()
        .expect("supervisor direct APLIC");
    let domain_description = description.domain();
    let destination = description.destination();
    assert_eq!(destination.contexts(), 1);
    assert_eq!(destination.index(), 0);
    let uart = tree
        .find_path(b"/soc/serial@10000000")
        .unwrap()
        .expect("QEMU UART");
    assert!(uart.compatible(b"ns16550a").unwrap());
    let range = uart.register(0).unwrap();
    assert!(range.length().get() >= 8);
    // Bare QEMU virt supplies this exact device mapping; the fixture owns
    // the register accesses, and uses no firmware console during reception.
    let mut serial =
        unsafe { RegisterWindow::admit(range, InternalAddress::new(range.start().get())) }.unwrap();
    let route = domain_description.route(&tree, uart).unwrap();
    assert_eq!(route.mode(), Mode::LevelHigh);
    assert_eq!(uart_read(&mut serial, 3) & 0x80, 0, "DLAB must be clear");
    assert_eq!(
        uart_read(&mut serial, 1),
        0,
        "firmware console must be polling"
    );
    let base = InternalAddress::new(domain_description.registers().start().get());
    // The single-Hart QEMU board, initial bare mapping, quiet device and
    // supervisor domain delegated by OpenSBI establish this test's ownership.
    let counter =
        unsafe { Counter::admit::<guest::CounterRegister>(timebase, boot.processor() as u64) }
            .unwrap();
    let clock = counter.clock();
    let mut mapping =
        unsafe { RegisterWindow::admit(domain_description.registers(), base) }.unwrap();
    assert_eq!(mapping.physical(), domain_description.registers());
    assert!(mapping.supports_u32(0));
    assert!(!mapping.supports_u32(1));
    let end = domain_description.registers().length().as_usize().unwrap();
    assert!(!mapping.supports_u32(end));
    assert!(!mapping.supports_u32(usize::MAX));
    // All of these requests fail before an actual bus access.
    use metal::memory::access::treaty::register::Error as DeviceError;
    assert_eq!(unsafe { mapping.read_u32(1) }, Err(DeviceError::Range));
    assert_eq!(
        unsafe { mapping.write_u32(end, 0) },
        Err(DeviceError::Range)
    );
    assert_eq!(
        unsafe { mapping.read_u32(usize::MAX) },
        Err(DeviceError::Range)
    );
    let serial_end = range.length().as_usize().unwrap();
    assert_eq!(
        unsafe { serial.read_u8(serial_end) },
        Err(DeviceError::Range)
    );
    assert_eq!(
        unsafe { serial.write_u8(usize::MAX, 0) },
        Err(DeviceError::Range)
    );
    let mut storage = [Source::Vacant; 1023];
    let storage = &mut storage[..domain_description.sources() as usize];
    assert!(matches!(
        unsafe { Domain::admit(description, &mut mapping, &mut [], local, Barrier::native()) },
        Err(aplic::Failure::Range)
    ));
    assert!(matches!(
        unsafe { Domain::admit(description, &mut mapping, storage, wrong, Barrier::native()) },
        Err(aplic::Failure::Scope)
    ));
    let (mut domain, mut context) =
        unsafe { Domain::admit(description, &mut mapping, storage, local, Barrier::native()) }
            .unwrap();
    assert_eq!(context.destination(), destination);
    assert_eq!(core::mem::size_of::<aplic::Source>(), 2);
    assert_eq!(domain.state(), aplic::State::Prepared);
    assert_eq!(domain.source(route.id()).unwrap(), aplic::Source::Vacant);
    assert_eq!(domain.source(0), Err(aplic::Failure::Range));
    unsafe { domain.configure(&mut context, route) }.unwrap();
    assert_eq!(
        domain.source(route.id()).unwrap(),
        aplic::Source::Masked(route.mode())
    );
    assert_eq!(
        domain.enable(&mut context, route.id()),
        Err(aplic::Failure::Busy)
    );
    assert!(matches!(
        domain.receiver(&mut context).unwrap().claim(),
        Err(aplic::Failure::Busy)
    ));
    assert_eq!(
        unsafe { domain.configure(&mut context, route) },
        Err(aplic::Failure::Busy)
    );
    unsafe { domain.open(&mut context) }.unwrap();
    assert_eq!(domain.state(), aplic::State::Open);
    assert_eq!(
        unsafe { domain.open(&mut context) },
        Err(aplic::Failure::Busy)
    );
    assert!(
        domain
            .receiver(&mut context)
            .unwrap()
            .claim()
            .unwrap()
            .is_none()
    );
    let mut previous = None;
    for round in 0..2 {
        domain.enable(&mut context, route.id()).unwrap();
        assert_eq!(
            domain.source(route.id()).unwrap(),
            aplic::Source::Enabled(route.mode())
        );
        assert_eq!(
            domain.enable(&mut context, route.id()),
            Err(aplic::Failure::Busy)
        );
        // Enable the actual device's transmitter-empty interrupt; no APLIC
        // software pending injection and no SBI console calls in this window.
        uart_write(&mut serial, 1, 2);
        uart_write(&mut serial, 0, b' ');
        let limit = clock
            .sample()
            .unwrap()
            .count()
            .checked_add(clock.frequency().get() * 2)
            .unwrap();
        assert_eq!(
            unsafe { receive(limit) },
            EXTERNAL,
            "supervisor external trap"
        );
        let receipt = {
            let mut receiver = domain.receiver(&mut context).unwrap();
            let claim =
                claim_consumer::receive(&mut receiver, route.id()).expect("real UART claim");
            assert_eq!(claim.priority(), 1);
            let receipt = claim.identity();
            receipt
        };
        assert_eq!(
            domain.source(route.id()).unwrap(),
            aplic::Source::Masked(route.mode())
        );
        assert_eq!(uart_read(&mut serial, 2) & 0x0f, 2, "UART THRE cause");
        uart_write(&mut serial, 1, 0);
        assert_eq!(
            unsafe { domain.retire_source(&mut context, route.id()) },
            Err(aplic::Failure::Busy)
        );
        assert_eq!(
            unsafe { domain.shut(&mut context) },
            Err(aplic::Failure::Busy)
        );
        assert_eq!(domain.state(), aplic::State::Open);
        let mut receiver = domain.receiver(&mut context).unwrap();
        let mut claim = claim_consumer::pending(&mut receiver, receipt);
        if let Some(old) = previous {
            assert_eq!(
                claim.confirm(ClaimConfirmation::observe(old)),
                Err(aplic::Failure::Scope)
            );
            assert!(receipt.round() > old.round());
        }
        previous = Some(receipt);
        assert_eq!(
            claim.confirm(ClaimConfirmation::observe(receipt)),
            Err(aplic::Failure::Busy)
        );
        // The device cause is clear, but retirement required the original
        // recorded claim above to settle before freeing this source.
        unsafe { consumer::finish(&mut claim, route.id(), Completion::Settled) };
        unsafe { domain.retire_source(&mut context, route.id()) }.unwrap();
        assert_eq!(domain.state(), aplic::State::Open);
        assert_eq!(domain.source(route.id()), Ok(Source::Vacant));
        assert_eq!(
            domain.enable(&mut context, route.id()),
            Err(aplic::Failure::Busy)
        );
        if round == 0 {
            unsafe { domain.configure(&mut context, route) }.unwrap();
        }
    }
    assert!(domain.receiver(&mut context).unwrap().current().is_none());
    assert!(
        domain
            .receiver(&mut context)
            .unwrap()
            .claim()
            .unwrap()
            .is_none()
    );
    // Mask an enabled, quiet source under its original route before the last
    // retirement. No interrupt or IDC shutdown is needed to return it.
    unsafe { domain.configure(&mut context, route) }.unwrap();
    domain.enable(&mut context, route.id()).unwrap();
    assert_eq!(
        unsafe { domain.retire_source(&mut context, route.id()) },
        Err(aplic::Failure::Busy)
    );
    domain.mask_source(&mut context, route.id()).unwrap();
    assert_eq!(domain.source(route.id()), Ok(Source::Masked(route.mode())));
    unsafe { domain.retire_source(&mut context, route.id()) }.unwrap();
    // Also exercise domain shutdown with a still-enabled, quiet source.
    // The original device has stopped and no IDC claim remains.
    unsafe { domain.configure(&mut context, route) }.unwrap();
    domain.enable(&mut context, route.id()).unwrap();
    assert_eq!(domain.source(route.id()), Ok(Source::Enabled(route.mode())));
    unsafe { domain.shut(&mut context) }.unwrap();
    assert_eq!(domain.state(), aplic::State::Shut);
    assert_eq!(
        domain.mask_source(&mut context, route.id()),
        Err(aplic::Failure::Busy)
    );
    assert_eq!(domain.source(route.id()).unwrap(), aplic::Source::Vacant);
    assert_eq!(
        unsafe { domain.open(&mut context) },
        Err(aplic::Failure::Busy)
    );
    assert_eq!(
        unsafe { domain.configure(&mut context, route) },
        Err(aplic::Failure::Busy)
    );
    assert_eq!(
        domain.enable(&mut context, route.id()),
        Err(aplic::Failure::Busy)
    );
    assert!(matches!(
        domain.receiver(&mut context).unwrap().claim(),
        Err(aplic::Failure::Busy)
    ));
    unsafe { domain.shut(&mut context) }.unwrap();
    assert_eq!(domain.state(), aplic::State::Shut);
    assert_eq!(uart_read(&mut serial, 1), 0);
    // Actual controller and device effects have settled before using the firmware console.
    drop(serial);
    boot_diagnostic::write("\nPASS device-window widths=2 rejected=5\n");
    boot_diagnostic::write(
        "\nPASS aplic-direct received=2 cleared=2 rebound=1 retained=2 shutdown=1\n",
    );
}

pub fn check(boot: Boot<'_>) {
    assert_eq!(boot.processor(), 0);

    // An enabled original line must reject admission without consuming it.
    // Global SIE stays masked throughout this actual CSR test.
    let status: usize;
    unsafe {
        core::arch::asm!("csrr {}, sstatus", out(reg) status, options(nostack, nomem));
    }
    assert_eq!(status & (1 << 1), 0);
    let original: usize;
    unsafe {
        core::arch::asm!("csrrs {}, sie, {}", out(reg) original, in(reg) 1_usize << 9, options(nostack));
    }
    assert_eq!(original & ((1 << 5) | (1 << 9)), 0);
    let rejected = matches!(Supervisor::take(), Err(ReceptionError::Context));
    let enabled: usize;
    unsafe {
        core::arch::asm!("csrrc {}, sie, {}", out(reg) enabled, in(reg) 1_usize << 9, options(nostack));
    }
    assert_ne!(enabled & (1 << 9), 0);
    assert!(rejected);

    {
        let mut reception = Supervisor::take().expect("original local reception");
        assert_eq!(reception.timer.hart(), boot.processor() as u64);
        assert_eq!(reception.external.hart(), boot.processor() as u64);
        assert!(matches!(Supervisor::take(), Err(ReceptionError::Busy)));
        timer_test(&boot, &mut reception.timer, &mut reception.external);
        external_test(&boot, &mut reception.external, &mut reception.timer);
    }
    let enabled: usize;
    unsafe {
        core::arch::asm!("csrr {}, sie", out(reg) enabled, options(nostack, nomem));
    }
    assert_eq!(enabled & ((1 << 5) | (1 << 9)), 0);
    assert!(matches!(Supervisor::take(), Err(ReceptionError::Busy)));
    boot_diagnostic::write("\nPASS supervisor-delivery preflight=1 busy=1 dropped=1\n");
}
