//! Prepare one resident execution and its actual local virtual timer route.

use core::{arch::asm, mem::MaybeUninit, ops::Range};
use guest::execution::Resident;
use limen_server::basis::unit::KernelProfile;
use limen_server::cross::execution::{self as handoff, Error, KernelBinding};
use limen_server::metal::processor::treaty::RuntimeEntry;

use limen_server::{
    basis::{
        room::{Admissions, Occupancy, Participants},
        unit::{Stacks, UnitRecord},
    },
    entry::boot::Boot,
    metal::{
        chrono::aarch64::{counter::VirtualCounter, description::GenericCounter},
        interrupt::aarch64::{
            gic::{
                GicV3,
                cpu_interface::CpuInterface,
                redistributor::{
                    Redistributor, Slot,
                    input::{Ppi, description::PrivateInterrupts},
                },
            },
            internal::timer::GenericTimer,
        },
        memory::access::treaty::register::RegisterWindow,
        platform::description::treaty::devicetree::DeviceTree,
        processor::treaty::{Dispatchers, Stack},
    },
};
use limen_treaty::model::{InternalAddress, PhysicalRange};

static mut STACKS: Stacks = Stacks::new();
static mut DIAGNOSTIC_STACKS: [Stack<{ 32 * 1024 }>; 2] = [const { Stack::new() }; 2];
static mut DIAGNOSTIC_RANGES: [Range<usize>; 2] = [0..0, 0..0];

fn supply_diagnostic_stacks() -> &'static mut Stacks {
    let stacks = unsafe { &mut *(&raw mut STACKS) };
    let supplied = unsafe { &mut *(&raw mut DIAGNOSTIC_STACKS) };
    for (index, stack) in supplied.iter_mut().enumerate() {
        let range = stack.range();
        for address in range.clone() {
            unsafe { (address as *mut u8).write_volatile(0xa7) };
        }
        unsafe { (*(&raw mut DIAGNOSTIC_RANGES))[index] = range };
        assert!(stacks.supply(index, stack).is_ok());
    }
    stacks
}

// Only called on the original dispatcher after Unit execution has stopped.
pub(super) fn report_diagnostic_stacks() {
    use core::fmt::Write;
    let ranges = unsafe { &*(&raw const DIAGNOSTIC_RANGES) };
    let mut output = limen_server::metal::platform::boot::treaty::console().unwrap();
    for (index, range) in ranges.iter().enumerate() {
        let first = range.clone().find(|address| unsafe {
            (*address as *const u8).read_volatile() != 0xa7
        }).unwrap_or(range.end);
        writeln!(output, "TRACE D: Unit stack {index} capacity={} touched={} untouched={}", range.len(), range.end - first, first - range.start).unwrap();
    }
}
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut ADMISSIONS: Admissions<2> = Admissions::new();
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = Dispatchers::new();
static mut EXECUTION: MaybeUninit<Resident> = MaybeUninit::uninit();
static mut RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();
static mut TREE: [u8; 2 * 1024 * 1024] = [0; 2 * 1024 * 1024];
static mut COUNTER: MaybeUninit<VirtualCounter<'static>> = MaybeUninit::uninit();

struct Initial {
    processor: usize,
    major_stack: Range<usize>,
    tree: DeviceTree<'static>,
    scenario: fn(Prepared) -> !,
    complete: fn() -> !,
}

/// The actual prepared owners, before any Runtime or Room admission.
pub(super) struct Prepared {
    pub(super) execution: &'static Resident,
    pub(super) counter: &'static VirtualCounter<'static>,
    pub(super) description: GenericTimer<'static>,
    pub(super) receiver: CpuInterface<'static>,
    pub(super) ppi: Ppi<'static, 'static>,
    pub(super) distributor: RegisterWindow<'static>,
    pub(super) control: u32,
    pub(super) complete: fn() -> !,
}

pub(super) fn run(mut boot: Boot<'_>, scenario: fn(Prepared) -> !, complete: fn() -> !) -> ! {
    let original = boot
        .device_tree_description()
        .expect("original checked DTB");
    let bytes = original.bytes();
    let storage = unsafe { &mut *(&raw mut TREE) };
    let retained = storage.get_mut(..bytes.len()).expect("QEMU DTB capacity");
    retained.copy_from_slice(bytes);
    let initial = Initial {
        processor: boot.processor(),
        major_stack: boot.stack_range(),
        tree: DeviceTree::new(retained).expect("retained checked DTB"),
        scenario,
        complete,
    };
    let execution = Resident::new(
        boot.take_major().expect("original major relation"),
        boot.terminal(),
        KernelProfile::Direct,
        supply_diagnostic_stacks(),
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .expect("original execution material");
    let execution = unsafe { (&mut *(&raw mut EXECUTION)).write(execution) };
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(schedule, initial)) };
    assert_eq!(
        handoff::attach(&execution.room, &execution.dispatchers),
        Err(Error::Unsupported)
    );
    unsafe { execution.dispatchers.run(entry) }.expect("resident dispatcher")
}

fn window(range: PhysicalRange) -> RegisterWindow<'static> {
    unsafe { RegisterWindow::admit(range, InternalAddress::new(range.start().get())).unwrap() }
}

/// The original Counter is resident after this fixture's native setup.
///
/// # Safety
/// The fixture has completed its one Counter initialization.
pub(super) unsafe fn counter() -> &'static VirtualCounter<'static> {
    unsafe { (&*(&raw const COUNTER)).assume_init_ref() }
}

fn schedule(initial: &'static Initial) -> ! {
    let stack: usize;
    unsafe { asm!("mov {}, sp", out(reg) stack, options(nostack, nomem)) };
    assert!(!initial.major_stack.contains(&stack));

    let tree = &initial.tree;
    let controller = GicV3::read(tree).unwrap().expect("physical GIC");
    let description = GenericCounter::describe(tree)
        .unwrap()
        .expect("virtual counter");
    let admitted = unsafe { VirtualCounter::admit(description, initial.processor) }.unwrap();
    unsafe { (&mut *(&raw mut COUNTER)).write(admitted) };
    let counter = unsafe { counter() };
    let bindings = PrivateInterrupts::read(tree, counter.source(), controller).unwrap();
    let description = GenericTimer::describe(tree, &bindings).unwrap();
    let mut slots = [const { Slot::EMPTY }; 8];
    let mut frame =
        unsafe { Redistributor::admit(controller, window(controller.redistributor()), &mut slots) }
            .unwrap()
            .find(|frame| frame.affinity() == initial.processor)
            .expect("original PE redistributor");
    for _ in 0..4096 {
        if frame.wake().is_ok() {
            break;
        }
    }
    assert!(frame.awake());
    let mut distributor = window(controller.distributor());
    let control = unsafe { distributor.read_u32(0) }.unwrap();
    // QEMU virt uses the single security-state distributor with non-secure
    // affinity routing. Enable its Group 1 forwarding and this PE's receiver.
    assert_ne!(control & (1 << 6), 0);
    unsafe {
        distributor.write_u32(0, control | (1 << 1)).unwrap();
        asm!(
            "dsb sy", "isb",
            "msr ICC_PMR_EL1, {}", "msr ICC_IGRPEN1_EL1, {}", "isb",
            in(reg) 0x80u64, in(reg) 1u64, options(nostack),
        );
    }
    let ppi = unsafe { frame.reserve_ppi(&bindings, description.virtual_interrupt(), 0x10) }
        .expect("original virtual timer PPI");
    let receiver = unsafe { CpuInterface::admit(frame) }
        .unwrap_or_else(|(_, reason)| panic!("timer GIC interface: {reason:?}"));
    let execution = unsafe { (&*(&raw const EXECUTION)).assume_init_ref() };
    (initial.scenario)(Prepared {
        execution,
        counter,
        description,
        receiver,
        ppi,
        distributor,
        control,
        complete: initial.complete,
    })
}
