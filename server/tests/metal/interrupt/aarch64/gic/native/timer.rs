//! Native acknowledgment, comparator stop, and completion on one PE.

use core::{
    arch::asm,
    ptr,
    sync::atomic::{AtomicBool, AtomicPtr, Ordering},
};
use {
    limen_server::{
        entry::hook::Binding,
        sync::treaty::{TurnAcquireError, TurnLock},
    },
    metal::{
        interrupt::{
            aarch64::internal::timer::LocalTimer,
            treaty::{StopTimer, TimerReceipt},
        },
        processor::treaty::{InstallError, Interrupt, RuntimeTrap},
    },
};

static IRQ_TURN: TurnLock<()> = TurnLock::new(());

type AfterReceipt = for<'frame> fn(&mut LocalTimer<'_, '_, 'static>, TimerReceipt<'frame>);

struct TimerRoute<'local, 'clock, 'tree> {
    timer: &'local mut LocalTimer<'clock, 'tree, 'static>,
    after: Option<AfterReceipt>,
}

struct LocalTimerRoute {
    active: AtomicPtr<()>,
    returned: AtomicBool,
}

static TIMER_ROUTE: Binding<LocalTimerRoute> = Binding::new(
    LocalTimerRoute {
        active: AtomicPtr::new(ptr::null_mut()),
        returned: AtomicBool::new(false),
    },
    handle_timer,
);
static VECTORS: RuntimeTrap = RuntimeTrap::new(TIMER_ROUTE.entry());

pub fn install() {
    try_install().expect("permanent virtual timer entry");
}

pub fn try_install() -> Result<(), InstallError> {
    unsafe { VECTORS.install() }
}

fn handle_timer(owner: &LocalTimerRoute, interrupt: Interrupt<'_>) {
    assert_eq!(IRQ_TURN.acquire(|_| ()), Err(TurnAcquireError::Context));
    let pointer = owner
        .active
        .load(Ordering::Acquire)
        .cast::<TimerRoute<'_, '_, '_>>();
    // Only the major processor enters here, while receive_timer exclusively
    // transfers the paired original owners to this handler.
    let route = unsafe { pointer.as_mut() }.expect("live timer route");
    let receipt = unsafe { route.timer.accept_interrupt(interrupt) }
        .unwrap()
        .expect("original virtual timer expiry");
    if let Some(after) = route.after {
        after(route.timer, receipt);
    }
    owner.returned.store(true, Ordering::Release);
}

pub fn capture<R>(
    timer: &mut LocalTimer<'_, '_, 'static>,
    after: Option<AfterReceipt>,
    run: impl FnOnce(&AtomicBool) -> R,
) -> R {
    let mut route = TimerRoute { timer, after };
    let owner = TIMER_ROUTE.owner();
    assert!(
        owner
            .active
            .swap(ptr::from_mut(&mut route).cast(), Ordering::Release)
            .is_null()
    );
    let result = run(&owner.returned);
    owner.active.store(ptr::null_mut(), Ordering::Relaxed);
    assert!(owner.returned.swap(false, Ordering::Acquire));
    result
}

pub fn receive(timer: &mut LocalTimer<'_, '_, 'static>, until: u64) {
    capture(timer, None, |returned| wait(returned, until));
}

pub fn wait(returned: &AtomicBool, until: u64) {
    let restored: usize;
    unsafe {
        asm!(
            "msr daifclr, #2",
            "isb",
            "2: ldarb w8, [{observed}]",
            "cbnz w8, 3f",
            "mrs x8, CNTVCT_EL0",
            "cmp x8, {until}",
            "b.lo 2b",
            "3: mrs {restored}, DAIF",
            "msr daifset, #2",
            "isb",
            observed = in(reg) returned.as_ptr(),
            until = in(reg) until,
            restored = out(reg) restored,
            out("x8") _,
            options(nostack),
        );
    }
    assert_eq!(restored & 0x80, 0);
}
