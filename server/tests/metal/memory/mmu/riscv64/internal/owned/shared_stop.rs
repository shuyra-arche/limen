//! A remotely issued SSIP stops a fixed-local Unit inside a non-yielding span.
use super::*;
use core::{
    arch::naked_asm,
    cell::UnsafeCell,
    sync::atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{Acquire, Release},
    },
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use {
    limen_server::{
        basis::{room::Occupancy, unit::End},
        cross::continuation::Current,
        entry::hook::Binding,
    },
    metal::{
        interrupt::{
            riscv64::internal::ipi::Receiver,
            treaty::{Issuance, NotifyProcessor},
        },
        processor::treaty::{Interrupt, RuntimeTrap, Sources},
    },
    metal_riscv64::interrupt::ipi::{IpiIssue, SendState, Sender, Target},
};

struct Local {
    receiver: Option<Receiver>,
    resident: Option<&'static Resident>,
    occupied: Option<Occupancy>,
}
// Only the receiving hart accesses this position. Masking or native capture
// separates the ordinary mutation from the interrupt handler.
struct Slot(UnsafeCell<Local>);
unsafe impl Sync for Slot {}
static HOOK: Binding<Slot> = Binding::new(
    Slot(UnsafeCell::new(Local {
        receiver: None,
        resident: None,
        occupied: None,
    })),
    interrupt,
)
.with_page_fault(|slot, fault| {
    let exec = unsafe { (&*slot.0.get()).resident }.unwrap();
    exec.dispatchers.retain_page_fault(fault).unwrap();
});
pub(super) static TRAP: RuntimeTrap = RuntimeTrap::new(HOOK.entry(), Sources::All);
static READY: AtomicBool = AtomicBool::new(false);
static REQUESTED: AtomicBool = AtomicBool::new(false);
static CAPTURED: AtomicBool = AtomicBool::new(false);
pub(super) static FUND_INTERRUPTS: AtomicUsize = AtomicUsize::new(0);
pub(super) static FUND_INTERRUPT_ROOT: AtomicUsize = AtomicUsize::new(0);
pub(super) static FUND_INTERRUPT_COMPARISON: AtomicUsize = AtomicUsize::new(0);

pub(super) fn funded_receiver(execution: &'static Resident) {
    // The actual peer owns the hook slot and interrupts are still masked.
    unsafe { (&mut *HOOK.owner().0.get()).resident = Some(execution) };
}

fn interrupt(slot: &Slot, interrupt: Interrupt<'_>) {
    use metal::interrupt::riscv64::internal::supervisor::Cause;
    if interrupt.cause() == Cause::Timer {
        let exec = unsafe { (&*slot.0.get()).resident }.unwrap();
        let (root, comparison): (usize, usize);
        unsafe {
            asm!("csrr {}, satp", "csrr {}, 0x14d",
                out(reg) root, out(reg) comparison, options(nostack, nomem));
        }
        assert!(
            exec.dispatchers
                .funded_interrupt(exec.terminal, interrupt)
                .unwrap()
        );
        FUND_INTERRUPT_ROOT.store(root, core::sync::atomic::Ordering::Relaxed);
        FUND_INTERRUPT_COMPARISON.store(comparison, core::sync::atomic::Ordering::Relaxed);
        FUND_INTERRUPTS.fetch_add(1, Release);
        return;
    }
    assert!(REQUESTED.load(Acquire));
    let local = unsafe { &mut *slot.0.get() };
    let exec = local.resident.unwrap();
    let occupied = local.occupied.unwrap();
    exec.dispatchers
        .request_ipi_stop(local.receiver.as_mut().unwrap(), interrupt, occupied)
        .unwrap();
    CAPTURED.store(true, Release);
}

unsafe extern "C" {
    static n11_wait_begin: u8;
    static n11_wait_end: u8;
}
#[unsafe(naked)]
unsafe extern "C" fn await_irq() -> ! {
    naked_asm!(
        ".global n11_wait_begin",
        "n11_wait_begin:",
        "csrsi sstatus,2",
        "2: j 2b",
        ".global n11_wait_end",
        "n11_wait_end:"
    );
}

fn run(current: &mut Current) -> u64 {
    let occupied = unsafe {
        current.allow_stop_in((&raw const n11_wait_begin).addr()..(&raw const n11_wait_end).addr())
    }
    .unwrap();
    let slot = unsafe { &mut *HOOK.owner().0.get() };
    // The Unit holds only plain local values before authorizing abandonment.
    slot.occupied = Some(occupied);
    slot.receiver.as_mut().unwrap().open().unwrap();
    READY.store(true, Release);
    unsafe { await_irq() }
}

pub(super) fn dispatch(exec: &'static Resident, input: &shared::Peer) {
    let cpu = smp::peer();
    unsafe {
        *HOOK.owner().0.get() = Local {
            receiver: Some(Receiver::admit(cpu).unwrap()),
            resident: Some(exec),
            occupied: None,
        };
    }
    let unit = unsafe {
        limen_server::cross::founding::create_with_context_permit(
            &exec.units,
            run,
            input.binding,
            input.permit,
            None,
        )
    }
    .unwrap();
    admission::submit(&exec.units, &exec.room, unit).unwrap();
    let leave = occupancy_entry::enter(&exec.units, &exec.room, &exec.dispatchers, exec.terminal)
        .unwrap()
        .unwrap();
    assert_eq!(leave.unit(), unit);
    assert!(CAPTURED.load(Acquire));
    assert!(input.original.closing());
    unsafe {
        (&mut *HOOK.owner().0.get())
            .receiver
            .as_mut()
            .unwrap()
            .shut()
    }
    .unwrap();
    occupancy_leave::vacate(&exec.units, &exec.room, &exec.dispatchers, leave).unwrap();
    ending::finish_end(&exec.units, &exec.room, unit).unwrap();
    assert_eq!(exec.units.reap(unit), Ok(End::Cancelled));
}

pub(super) fn notify_plic_user<'tree>(boot: &Boot<'tree>, state: &mut SendState<'tree>) {
    use super::user_plic::{FIRST_TIMER_TICKS, IPI_CAPTURED, OLDER_HINT, USER_READY};
    smp::await_condition(|| USER_READY.load(Acquire), "mixed User receive window");
    let start: u64;
    unsafe { asm!("rdtime {}", out(reg) start, options(nostack, nomem)) };
    smp::await_condition(
        || {
            let current: u64;
            unsafe { asm!("rdtime {}", out(reg) current, options(nostack, nomem)) };
            current.wrapping_sub(start) >= FIRST_TIMER_TICKS
        },
        "first Sstc window before SBI delivery",
    );
    for _ in 0..4 {
        send(boot, state);
        smp::await_condition(
            || IPI_CAPTURED.load(Acquire) || OLDER_HINT.load(Acquire),
            "original SBI source settled or rechecked before User entry",
        );
        if IPI_CAPTURED.load(Acquire) {
            return;
        }
        assert!(OLDER_HINT.swap(false, core::sync::atomic::Ordering::AcqRel));
    }
    panic!("no native software interrupt in the mixed window");
}

// A confirmed SBI send can be serviced before re-entry after a timer trap.
// Issue another distinct hint only after the receiver acknowledged that case.
// Never advance the User phase here or treat a recheck as an interruption.
fn interrupt_published<'tree>(
    boot: &Boot<'tree>,
    state: &mut SendState<'tree>,
    completed: u64,
) -> IpiIssue<'tree> {
    use super::user_doorbell::RECHECKS;

    let phase = super::user::published_doorbell_phase();
    let mut previous = None;
    for _ in 0..4 {
        let before = RECHECKS.load(Acquire);
        let issue = send(boot, state);
        assert_ne!(previous, Some(issue));
        smp::await_condition(
            || phase.load(Acquire) == completed || RECHECKS.load(Acquire) != before,
            "published User left or acknowledged the pre-entry hint",
        );
        if phase.load(Acquire) == completed {
            return issue;
        }
        assert_eq!(RECHECKS.load(Acquire), before + 1);
        previous = Some(issue);
    }
    panic!("no native software interrupt in the published User window");
}

pub(super) fn notify_published_user<'tree>(boot: &Boot<'tree>, state: &mut SendState<'tree>) {
    let phase = super::user::published_doorbell_phase();
    smp::await_condition(
        || phase.load(Acquire) == 1,
        "first published User receive window",
    );
    // The same Unit keeps running on the peer for several of its 15 ms
    // native timer windows before the original SBI sender interrupts it.
    let start: u64;
    unsafe { asm!("rdtime {}", out(reg) start, options(nostack, nomem)) };
    smp::await_condition(
        || {
            let now: u64;
            unsafe { asm!("rdtime {}", out(reg) now, options(nostack, nomem)) };
            now.wrapping_sub(start) >= 530_000
        },
        "Sstc observation interval before the first SBI send",
    );
    let first = interrupt_published(boot, state, 3);
    let earlier = send(boot, state);
    assert_ne!(first, earlier);
    phase.store(4, Release);
    smp::await_condition(
        || phase.load(Acquire) == 6,
        "second published User receive window",
    );
    let second = interrupt_published(boot, state, 8);
    assert_ne!(earlier, second);
    let outside = send(boot, state);
    assert_ne!(second, outside);
    phase.store(9, Release);
}

pub(super) fn notify_user<'tree>(boot: &Boot<'tree>, state: &mut SendState<'tree>) {
    let phase = super::user::ipi_phase();
    smp::await_condition(
        || phase.load(Acquire) == 1,
        "the actual User instruction publishes the receive phase",
    );
    let original = send(boot, state);
    smp::await_condition(
        || phase.load(Acquire) == 2,
        "the same receiver settles its first User IPI",
    );
    let later = send(boot, state);
    assert_ne!(original, later);
}

pub(super) fn stop<'tree>(
    boot: &Boot<'tree>,
    peer: &'static metal::memory::mmu::internal::Peer,
    state: &mut SendState<'tree>,
) {
    smp::await_condition(|| READY.load(Acquire), "remote Unit stop window");
    peer.close();
    assert!(!peer.returned());
    REQUESTED.store(true, Release);
    send(boot, state);
}

fn send<'tree>(boot: &Boot<'tree>, state: &mut SendState<'tree>) -> IpiIssue<'tree> {
    let cpus = boot.riscv_cpus();
    let sbi = boot.sbi_services();
    let mut sender = unsafe {
        Sender::bind(
            cpus,
            boot.processor(),
            state,
            sbi.hart_state_management().unwrap().unwrap(),
            sbi.ipi().unwrap().unwrap(),
        )
    }
    .unwrap();
    let target = Target::describe(&cpus.cpu(smp::peer() as u64).unwrap()).unwrap();
    let mut route = unsafe { sender.bind_ipi(&target) }.unwrap();
    match route.notify().unwrap() {
        Issuance::Confirmed(issue) => issue,
        _ => panic!("SBI didn't confirm the original send"),
    }
}
