use core::sync::atomic::{AtomicUsize, Ordering};
use guest::LocalStorage;
use metal::boot::treaty as boot_diagnostic;
use metal::model::PhysicalAddress;
use metal_x86_64::interrupt::apic;
use {limen_server::utils::sync::treaty::Supply, metal::processor::treaty::Stack};
use {
    metal::processor::treaty::{LaunchRecord, StartError},
    metal_x86_64::interrupt::apic::Startup,
};

use limen_server::entry::boot::Boot;
use uefi_fixture::{self as fixture, q35::delay};

static MINOR_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static MINOR_LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static MINOR: LaunchRecord = LaunchRecord::new(&MINOR_STACK, &MINOR_LOCAL);

static FAILURE_DELAY_CALLS: AtomicUsize = AtomicUsize::new(0);
static OTHER_MINOR_STACK: Stack<{ 32 * 1024 }> = Stack::new();
static OTHER_MINOR_LOCAL: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static OTHER_MINOR: LaunchRecord = LaunchRecord::new(&OTHER_MINOR_STACK, &OTHER_MINOR_LOCAL);

fn reject_before_send(_: u32) -> bool {
    false
}

fn reject_after_init(microseconds: u32) -> bool {
    match FAILURE_DELAY_CALLS.fetch_add(1, Ordering::Relaxed) {
        0 => {
            assert_eq!(microseconds, 1);
            delay(microseconds)
        }
        1 => {
            assert_eq!(microseconds, 10_000);
            false
        }
        _ => panic!("a later command followed the uncertain INIT"),
    }
}

fn forbidden(_: usize, _: usize) -> ! {
    panic!("failure fixture must never enter the target")
}

fn check_failure(startup: &mut Startup, target: usize) {
    let Startup::Xapic {
        trampoline, delay, ..
    } = startup;
    let page = PhysicalAddress::new(trampoline.addr().get() as u64);
    *delay = reject_before_send;
    // MP Services identified this inactive target. No SIPI will be sent
    // in either attempt, and the original reserved low page remains live.
    assert_eq!(
        unsafe { MINOR.start(target, forbidden, 0, startup) },
        Err(StartError::Rejected(-1))
    );
    let Startup::Xapic {
        controller, delay, ..
    } = startup;
    assert_eq!(controller.launch_state(), apic::launch::State::Idle);
    assert!(!MINOR.ready());
    *delay = reject_after_init;

    assert_eq!(
        unsafe { MINOR.start(target, forbidden, 0, startup) },
        Err(StartError::Unconfirmed(-1))
    );
    assert_eq!(FAILURE_DELAY_CALLS.load(Ordering::Relaxed), 2);
    let expected = apic::launch::State::Unconfirmed(apic::launch::Effect {
        processor: u8::try_from(target).unwrap(),
        page,
        stage: apic::launch::Stage::Init,
    });
    let Startup::Xapic { controller, .. } = startup;
    assert_eq!(controller.launch_state(), expected);
    assert!(!MINOR.ready());

    // The original launch is retained. A second unused launch record also
    // cannot use the uncertain ICR or rewrite the original trampoline.
    assert_eq!(
        unsafe { MINOR.start(target, forbidden, 1, startup) },
        Err(StartError::Busy)
    );
    assert_eq!(
        unsafe { OTHER_MINOR.start(target, forbidden, 2, startup) },
        Err(StartError::Rejected(-1))
    );
    let Startup::Xapic { controller, .. } = startup;
    assert_eq!(controller.launch_state(), expected);
    assert_eq!(FAILURE_DELAY_CALLS.load(Ordering::Relaxed), 2);
    assert!(!OTHER_MINOR.ready());
    boot_diagnostic::write(
        "PASS local-apic-failure target-rejected=1 before=1 after-init=1 retained=1 blocked=2\n",
    );
}

pub fn check(boot: Boot<'_>) {
    let view = fixture::check_handoff(&boot, Some(&MINOR));
    let mut startup = fixture::inspect(&boot, &view);
    let Startup::Xapic { controller, .. } = &startup;
    assert!(!controller.can_start(boot.processor()));
    assert!(!controller.can_start(255));
    check_failure(&mut startup, fixture::target());
    // Keep the original uncertain launch resident through shutdown.
    assert!(!MINOR.ready());
}
