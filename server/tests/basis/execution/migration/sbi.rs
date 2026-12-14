//! SBI admission and native wake for the shared cross-processor migration.

use core::{
    arch::{asm, naked_asm},
    cell::UnsafeCell,
    hint::spin_loop,
    mem::MaybeUninit,
    ptr,
    sync::atomic::{
        AtomicBool, AtomicPtr, AtomicU32,
        Ordering::{Acquire, Relaxed, Release},
    },
};
use guest::execution::Resident;
use limen_server::cross::admission;
use limen_server::cross::continuation::Current;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::ending::Error as EndingError;
use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use metal_riscv64::processor::execution::component::{Component, Floating, Image, Pause, Segment};
use {
    limen_server::{
        basis::{
            room::IdleObservation,
            unit::{End, Lifecycle, UnitId},
        },
        entry::{boot::Boot, hook::Binding},
    },
    metal::{
        interrupt::{
            treaty::reception::ipi::{Receiver, Wake},
            treaty::{Issuance, NotifyProcessor},
        },
        processor::treaty::{
            Interrupt, LaunchRecord, RiscvCpus, RuntimeTrap, Sources, Startup, extension::Supply,
        },
    },
    metal_riscv64::{
        chrono::description::RiscvTimebase,
        interrupt::ipi::{SendState, Sender, Target},
    },
};

struct Reception {
    receiver: UnsafeCell<Option<Receiver>>,
    received: AtomicBool,
}

// This receiver belongs to the minor. Every ordinary borrow ends before
// SIE can be enabled and the installed software IRQ cannot nest.
unsafe impl Sync for Reception {}

static RECEPTION: Binding<Reception> = Binding::new(
    Reception {
        receiver: UnsafeCell::new(None),
        received: AtomicBool::new(false),
    },
    interrupt,
);
static TRAP: RuntimeTrap = RuntimeTrap::new(RECEPTION.entry(), Sources::Software);
static HERTZ: AtomicU32 = AtomicU32::new(0);
static WAITING: AtomicBool = AtomicBool::new(false);
static SETTLED: AtomicBool = AtomicBool::new(false);
const RESULT: u64 = 37;
pub(super) const EXTENSION_RESULT: u64 = 81;
static CPUS: AtomicPtr<()> = AtomicPtr::new(ptr::null_mut());
static mut PEER_COMPONENT: MaybeUninit<Component> = MaybeUninit::uninit();
static mut EXTENSION_MATERIAL: [u64; 33] = [0; 33];
static mut EXTENSION_SEGMENT: MaybeUninit<Segment<'static>> = MaybeUninit::uninit();
static mut EXTENSION_SUPPLY: MaybeUninit<Supply> = MaybeUninit::uninit();

fn cpu_scope() -> &'static RiscvCpus<'static> {
    // The guest retains its original CPU description through both native
    // dispatchers and exits without returning from the original Boot entry.
    unsafe { CPUS.load(Acquire).cast::<RiscvCpus<'static>>().as_ref() }.unwrap()
}

fn interrupt(reception: &Reception, interrupt: Interrupt<'_>) {
    let receiver = unsafe { (&mut *reception.receiver.get()).as_mut().unwrap() };
    receiver.acknowledge_interrupt(&interrupt).unwrap();
    assert!(!reception.received.swap(true, Relaxed));
}

fn count() -> u64 {
    let count;
    unsafe { asm!("rdtime {}", out(reg) count, options(nostack, nomem)) };
    count
}

fn await_ready(processor: usize, idle: IdleObservation) {
    unsafe { TRAP.install() }.unwrap();
    let owner = RECEPTION.owner();
    let mut receiver = unsafe { Receiver::admit(processor) }.unwrap();
    receiver.open().unwrap();
    assert_eq!(receiver.pending(), Ok(false));
    unsafe { owner.receiver.get().write(Some(receiver)) };

    let start = count();
    let limit = 5 * u64::from(HERTZ.load(Relaxed));
    {
        let receiver = unsafe { (&*owner.receiver.get()).as_ref().unwrap() };
        loop {
            let result = unsafe {
                receiver.wait(|| {
                    let changed = idle.changed();
                    if !WAITING.load(Relaxed) {
                        assert!(!changed);
                        WAITING.store(true, Release);
                    }
                    changed
                })
            };
            if result.unwrap() != Wake::Recheck {
                break;
            }
            assert!(count().wrapping_sub(start) < limit);
        }
        while !receiver.pending().unwrap() {
            assert!(count().wrapping_sub(start) < limit);
            spin_loop();
        }
    }
    while !owner.received.load(Relaxed) {
        assert!(count().wrapping_sub(start) < limit);
        unsafe {
            asm!(
                "csrsi sstatus, 2",
                "nop",
                "csrci sstatus, 2",
                options(nostack)
            )
        };
    }
    assert!(idle.changed());
    let mut receiver = unsafe { (&mut *owner.receiver.get()).take().unwrap() };
    assert_eq!(receiver.pending(), Ok(false));
    unsafe { receiver.shut() }.unwrap();
}

fn notified(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), super::PEER.load(Relaxed));
    RESULT
}

pub(super) fn dispatch_notified(execution: &'static Resident, processor: usize) {
    let idle = execution
        .room
        .observe_idle(&execution.dispatchers)
        .unwrap()
        .expect("compatible queue empty");
    await_ready(processor, idle);
    let occupancy = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("notified Ready Unit");
    assert_eq!(occupancy.processor(), processor);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(occupancy)));
    assert_eq!(
        ending::finish_end(&execution.units, &execution.room, occupancy.unit()),
        Err(EndingError::Busy)
    );
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        occupancy,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, occupancy.unit()).unwrap();
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    SETTLED.store(true, Release);
}

fn await_flag(flag: &AtomicBool, state: &str) {
    let start = count();
    let limit = 5 * u64::from(HERTZ.load(Relaxed));
    while !flag.load(Acquire) {
        assert!(count().wrapping_sub(start) < limit, "{state}");
        spin_loop();
    }
}

pub(super) fn submit_and_notify(boot: &Boot<'_>, execution: &Resident, processor: usize) {
    assert!(matches!(
        execution.room.observe_idle(&execution.dispatchers),
        Err(limen_server::basis::room::Error::Dispatcher(
            metal::processor::treaty::DispatchError::Unsupported
        ))
    ));
    let unit =
        unsafe { limen_server::cross::founding::create_migratable(&execution.units, notified) }
            .unwrap();
    let cpus = boot.riscv_cpus();
    let services = boot.sbi_services();
    let target = Target::describe(&cpus.cpu(processor as u64).unwrap()).unwrap();
    // This scenario's only sender uses the original CPU description and
    // retains the issuance state until the peer has dispatched and left.
    let mut state = SendState::FRESH;
    let mut sender = unsafe {
        Sender::bind(
            cpus,
            boot.processor(),
            &mut state,
            services.hart_state_management().unwrap().unwrap(),
            services.ipi().unwrap().unwrap(),
        )
    }
    .unwrap();
    await_flag(&WAITING, "minor fixed idle observation");
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    let mut route = unsafe { sender.bind_ipi(&target) }.unwrap();
    assert!(matches!(route.notify(), Ok(Issuance::Confirmed(_))));
    assert_eq!(route.pending(), Ok(None));
    await_flag(&SETTLED, "minor Room leave");
    assert_eq!(
        execution.units.lifecycle(unit),
        Ok(Lifecycle::Ended(End::Returned { value: RESULT }))
    );
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RESULT })
    );
    metal::boot::treaty::write(
        "PASS room-idle resident_dispatcher=1 pre_attach_submit=1 sbi_ipi=1 ack=1 dispatched=1 leave=1\n",
    );
}

fn observe(minor: &LaunchRecord, _: usize) {
    let sp: usize;
    unsafe { core::arch::asm!("mv {}, sp", out(reg) sp, options(nomem, nostack)) };
    assert!(minor.ready() && minor.stack_range().contains(&sp));
    let (shape, component) = unsafe { Component::floating(cpu_scope()) }.unwrap();
    assert_eq!(shape, Floating::Double);
    unsafe { (&mut *(&raw mut PEER_COMPONENT)).write(component) };
}

pub fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    CPUS.store(ptr::from_ref(boot.riscv_cpus()).cast_mut().cast(), Release);
    let tree = boot.device_tree_description().unwrap();
    let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
    HERTZ.store(timebase.hertz(), Relaxed);
    let target = (0..4)
        .filter(|hart| *hart != boot.processor())
        .find(|hart| {
            boot.riscv_cpus()
                .cpu(*hart as u64)
                .is_some_and(|cpu| cpu.enabled())
        })
        .expect("another enabled Hart");
    let service = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .expect("SBI HSM");
    super::run(
        boot,
        target,
        Startup::Sbi(service),
        observe,
        |_| {},
        complete,
    )
}

pub(super) fn extension_unit(execution: &Resident) -> UnitId {
    let (shape, component) = unsafe { Component::floating(cpu_scope()) }.unwrap();
    assert_eq!(shape, Floating::Double);
    // The minor published its exact admitted shape before announcing Ready.
    let supply = unsafe {
        let peer = (&raw const PEER_COMPONENT).read().assume_init();
        let image = Image::new(component, &mut *(&raw mut EXTENSION_MATERIAL)).unwrap();
        let segment = Segment::new(image, None, migrate_float, 0)
            .unwrap()
            .with_floating_peer(peer)
            .unwrap();
        (&mut *(&raw mut EXTENSION_SEGMENT)).write(segment).supply()
    };
    let supply = unsafe { (&mut *(&raw mut EXTENSION_SUPPLY)).write(supply) };
    unsafe {
        limen_server::cross::founding::create_segment(&execution.units, run_extension, supply, None)
    }
    .unwrap()
}

fn run_extension(current: &mut Current) -> u64 {
    assert_eq!(current.processor(), super::MAJOR.load(Relaxed));
    let result = unsafe { current.run_segment() }.unwrap();
    assert_eq!(current.processor(), super::MAJOR.load(Relaxed));
    result as u64
}

#[unsafe(naked)]
unsafe extern "C" fn migrate_float(_window: *mut (), _pause: Pause, _argument: usize) -> usize {
    naked_asm!(
        "addi sp, sp, -32",
        "sd ra, 0(sp)",
        "sd s0, 8(sp)",
        "sd s1, 16(sp)",
        "mv s0, a0",
        "mv s1, a1",
        "li t0, 51",
        "fmv.d.x f20, t0",
        "li t0, 0x21",
        "csrw fcsr, t0",
        "jalr s1",
        "fmv.x.d t0, f20",
        "li t1, 51",
        "bne t0, t1, 3f",
        "csrr t0, fcsr",
        "li t1, 0x21",
        "bne t0, t1, 3f",
        "li t0, {result}",
        "fmv.d.x f20, t0",
        "li t0, 0x40",
        "csrw fcsr, t0",
        "mv a0, s0",
        "jalr s1",
        "csrr t0, fcsr",
        "li t1, 0x40",
        "bne t0, t1, 3f",
        "fmv.x.d a0, f20",
        "j 4f",
        "3: li a0, 0",
        "4: ld s1, 16(sp)",
        "ld s0, 8(sp)",
        "ld ra, 0(sp)",
        "addi sp, sp, 32",
        "ret",
        result = const EXTENSION_RESULT,
    );
}
