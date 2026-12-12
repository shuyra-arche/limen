//! Room dispatch across native GIC interruption and idle wake.

use core::{
    cell::UnsafeCell,
    hint::black_box,
    mem::{MaybeUninit, size_of},
    sync::atomic::{AtomicUsize, Ordering::Release},
};
use guest::execution::Resident;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::admission;
use limen_server::cross::continuation::ending;
use limen_server::cross::continuation::{Current, KernelBinding};
use limen_server::cross::occupancy::Error as OccupancyError;

use limen_server::cross::occupancy::entry as occupancy_entry;
use limen_server::cross::occupancy::leave as occupancy_leave;
use limen_server::cross::participation;
use metal::processor::treaty::DispatchError;
use metal::processor::treaty::RuntimeEntry;
use {
    limen_server::{
        basis::{
            room::{AdmissionId, Admissions, Occupancy, Participants},
            unit::{End, Lifecycle, Stacks, UnitId, UnitRecord},
        },
        entry::boot::Boot,
        utils::sync::treaty::LeafLock,
    },
    metal::processor::treaty::Dispatchers,
    metal_aarch64::interrupt::gic::redistributor::Frame,
};

const RETURN: u64 = 0x4b17;
const WOKEN_RETURN: u64 = 0x5a91;

static mut STACKS: Stacks = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::UNIT }>; 2] = [const { Stack::new() }; 2];
    Stacks::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut ADMISSIONS: Admissions<1> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = {
    use metal::processor::treaty::{Stack, stack};
    static mut STORAGE: [Stack<{ stack::MINOR }>; 1] = [const { Stack::new() }; 1];
    Dispatchers::resident(unsafe { &mut *(&raw mut STORAGE) })
};
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static RUNTIME: RuntimeEntry<()> = RuntimeEntry::new(dispatch, ());
static PUBLISHED: LeafLock<Option<(UnitId, AdmissionId)>> = LeafLock::new(None);
static FINISHED: AtomicUsize = AtomicUsize::new(0);

struct LocalFrame(UnsafeCell<Option<Frame<'static>>>);

// The original minor is the sole accessor. The fixture transfers the frame
// between that processor's Unit and dispatcher only at ordinary boundaries.
unsafe impl Sync for LocalFrame {}

static FRAME: LocalFrame = LocalFrame(UnsafeCell::new(None));

pub(super) fn admit(boot: &mut Boot<'_>) {
    let major = boot.take_major().expect("original major relation");
    let execution = Resident::new(
        major,
        boot.terminal(),
        KernelProfile::Direct,
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .expect("actual Room and Unit material");
    unsafe { (&raw mut EXECUTION).write(MaybeUninit::new(execution)) };
}

fn execution() -> &'static Resident {
    // The major publishes the initialized execution owner before PSCI starts
    // the minor. It remains resident for the duration of the native guest.
    unsafe { (&*(&raw const EXECUTION)).assume_init_ref() }
}

pub(super) fn in_interrupt() {
    assert_eq!(
        execution().dispatchers.pending_leave(),
        Err(DispatchError::Context)
    );
    assert!(matches!(
        execution().room.observe_idle(&execution().dispatchers),
        Err(limen_server::basis::room::Error::Dispatcher(
            metal::processor::treaty::DispatchError::Context
        ))
    ));
}

fn take_frame() -> Frame<'static> {
    unsafe { (&mut *FRAME.0.get()).take().expect("original minor frame") }
}

fn retain(frame: Frame<'static>) {
    let slot = unsafe { &mut *FRAME.0.get() };
    assert!(slot.is_none());
    *slot = Some(frame);
}

fn receive(current: &mut Current) -> u64 {
    let mark = black_box(RETURN);
    let address = black_box(&mark) as *const u64 as usize;
    let stack = (&raw const STACKS).addr();
    assert!((stack..stack + size_of::<Stacks>()).contains(&address));
    assert_eq!(execution().dispatchers.pending_leave(), Ok(None));
    assert!(matches!(
        execution().room.observe_idle(&execution().dispatchers),
        Err(limen_server::basis::room::Error::Dispatcher(
            metal::processor::treaty::DispatchError::Busy
        ))
    ));
    let frame = super::scenario::interrupt_unit(take_frame(), current.processor());
    assert_eq!(execution().dispatchers.pending_leave(), Ok(None));
    assert_eq!(
        occupancy_entry::enter(
            &execution().units,
            &execution().room,
            &execution().dispatchers,
            execution().terminal
        ),
        Err(OccupancyError::Busy)
    );
    retain(frame);
    current.yield_now().unwrap();
    assert_eq!(execution().dispatchers.pending_leave(), Ok(None));
    assert_eq!(black_box(&mark) as *const u64 as usize, address);
    black_box(mark)
}

fn dispatch(_: &'static ()) -> ! {
    let execution = execution();
    participation::attach(&execution.room, &execution.dispatchers)
        .expect("actual minor Room participation");
    let unit = unsafe { limen_server::cross::founding::create(&execution.units, receive) }.unwrap();
    let admission = admission::submit(&execution.units, &execution.room, unit).unwrap();
    // Room's single admission is exhausted while a second Unit and stack
    // are still available. A failed Submit leaves that Unit dormant.
    let dormant = unsafe {
        limen_server::cross::founding::create(&execution.units, |_| panic!("unadmitted Unit ran"))
    }
    .unwrap();
    assert_eq!(
        admission::submit(&execution.units, &execution.room, dormant),
        Err(limen_server::cross::admission::Error::Capacity)
    );
    ending::stop_dormant(&execution.units, &execution.room, dormant).unwrap();
    ending::finish_end(&execution.units, &execution.room, dormant).unwrap();
    assert_eq!(execution.units.reap(dormant), Ok(End::Cancelled));
    let leaving = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("occupied Kernel Unit");
    assert_eq!(leaving.unit(), unit);
    assert_eq!(leaving.admission(), admission);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leaving)));
    assert_eq!(execution.units.lifecycle(unit), Ok(Lifecycle::Living));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        leaving,
    )
    .unwrap();

    let ended = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("original Unit resumed");
    assert_eq!(ended.unit(), unit);
    assert_eq!(ended.admission(), admission);
    assert_ne!(ended, leaving);
    assert_eq!(
        occupancy_leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            leaving
        ),
        Err(OccupancyError::Gone)
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(ended)));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        ended,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned { value: RETURN })
    );
    assert_eq!(execution.dispatchers.pending_leave(), Ok(None));
    assert_eq!(
        occupancy_entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal
        ),
        Ok(None)
    );

    let frame = wake_dispatcher(execution, take_frame());
    FINISHED.store(1, Release);
    super::scenario::resume_minor(frame)
}

pub(super) fn publish_ready() {
    let execution = execution();
    let unit = unsafe {
        limen_server::cross::founding::create_migratable(&execution.units, |_| WOKEN_RETURN)
    }
    .expect("peer Kernel Unit");
    let admission =
        admission::submit(&execution.units, &execution.room, unit).expect("peer Ready publication");
    PUBLISHED
        .acquire(|slot| assert!(slot.replace((unit, admission)).is_none()))
        .unwrap();
}

fn wake_dispatcher(execution: &'static Resident, frame: Frame<'static>) -> Frame<'static> {
    let processor = frame.affinity();
    let idle = execution
        .room
        .observe_idle(&execution.dispatchers)
        .unwrap()
        .expect("empty compatible Ready queue");
    assert!(!idle.changed());
    let frame = super::scenario::wake_room(frame, processor, &idle);
    assert!(idle.changed());
    assert!(
        execution
            .room
            .observe_idle(&execution.dispatchers)
            .unwrap()
            .is_none()
    );
    let (unit, admission) = PUBLISHED
        .acquire(Option::take)
        .unwrap()
        .expect("peer's exact Unit and admission");
    let leave = occupancy_entry::enter(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        execution.terminal,
    )
    .unwrap()
    .expect("dispatch the peer's Unit");
    assert_eq!(leave.unit(), unit);
    assert_eq!(leave.admission(), admission);
    assert_eq!(leave.processor(), processor);
    assert_eq!(execution.dispatchers.pending_leave(), Ok(Some(leave)));
    occupancy_leave::vacate(
        &execution.units,
        &execution.room,
        &execution.dispatchers,
        leave,
    )
    .unwrap();
    ending::finish_end(&execution.units, &execution.room, unit).unwrap();
    assert_eq!(
        execution.units.reap(unit),
        Ok(End::Returned {
            value: WOKEN_RETURN
        })
    );
    let drained = execution
        .room
        .observe_idle(&execution.dispatchers)
        .unwrap()
        .expect("drained Ready queue");
    assert!(!drained.changed());
    frame
}

pub(super) fn start(frame: Frame<'static>) -> ! {
    retain(frame);
    let execution = execution();
    assert_eq!(
        participation::attach(&execution.room, &execution.dispatchers),
        Err(limen_server::cross::participation::Error::Unsupported)
    );
    unsafe { execution.dispatchers.run(&RUNTIME) }.expect("resident minor dispatcher")
}

pub(super) fn check_departure() {
    super::scenario::await_round(&FINISHED, 1);
}
