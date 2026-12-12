//! Cooperative execution on the exact original private mapping.
use super::{BYTES, GUARD, Mapping, STACK};
use core::{
    arch::asm,
    fmt::Write,
    mem::MaybeUninit,
    ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering::Relaxed},
};
use {
    limen_server::{
        basis::{
            nest::{DeckPermit, Nest},
            pend::HoldingAccess,
            room::{Admissions, Occupancy, Participants, Room},
            unit::{End, Lifecycle, Stacks, UnitRecord},
        },
        cross::{
            admission,
            continuation::{Current, KernelBinding, UnitPool, ending},
            custody::internal::{Binding, Custody},
            founding::create_with_context_permit,
            occupancy::{self, entry, leave, prepared},
            participation::{self, establishment::establish_in},
        },
        utils::sync::treaty::TurnMode::Fast,
    },
    metal::{
        boot::treaty,
        processor::treaty::{DispatchSet, Dispatchers, Major, RuntimeEntry, Terminal},
    },
};

#[cfg(target_arch = "aarch64")]
type Native = metal::memory::mmu::internal::aarch64::context::Controls;
#[cfg(not(target_arch = "aarch64"))]
type Native = u64;

pub(in super::super) type ResidentCustody = Custody<'static, 'static>;

struct Execution {
    units: UnitPool,
    room: Room,
    dispatchers: &'static DispatchSet<Occupancy>,
    binding: Binding,
    terminal: Terminal,
    native: Native,
    permit: HoldingAccess<DeckPermit>,
    mapping: Mapping,
    nest: &'static Nest,
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    dispatch_range: core::ops::Range<usize>,
}

#[inline(never)]
pub(in super::super) fn run(
    major: Major,
    custody: &'static mut ResidentCustody,
    mapping: Mapping,
    permit: HoldingAccess<DeckPermit>,
    terminal: Terminal,
    native: Native,
) -> ! {
    static mut STACKS: Stacks<1> = Stacks::new();
    static mut UNITS: [UnitRecord<KernelBinding>; 1] = [UnitRecord::EMPTY];
    static mut ADMISSIONS: Admissions<1> = Admissions::new();
    static mut PARTICIPANTS: Participants<1> = Participants::new();
    static mut DISPATCH: Dispatchers<Occupancy, 1> = Dispatchers::new();
    static mut SET: MaybeUninit<DispatchSet<Occupancy>> = MaybeUninit::uninit();
    static mut ENTRY: MaybeUninit<RuntimeEntry<Execution>> = MaybeUninit::uninit();

    let stacks = unsafe { &mut *(&raw mut STACKS) };
    // The Cell above has exactly one accepted use; neither the physical
    // identity alias nor any other grant is used. The sole native Custody
    // remains in its permanent receiving position after this transfer.
    let nest = custody.nest();
    let binding = unsafe { custody.supply_resident_stack(mapping.view, stacks, Fast) }
        .map_err(|(_, reason)| reason)
        .unwrap();
    let dispatch = unsafe { &mut *(&raw mut DISPATCH) };
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    let dispatch_range = {
        use metal::processor::treaty::Stack;
        // This fixture pays for the larger Debug context-founding working
        // set without changing the default resident stack on any target.
        static mut DISPATCH_STACK: Stack<{ 64 * 1024 }> = Stack::new();
        let stack = unsafe { &mut *(&raw mut DISPATCH_STACK) };
        let range = stack.range();
        dispatch.supply(0, stack).ok().unwrap();
        range
    };
    let (units, room, dispatchers) = establish_in(
        major,
        binding,
        stacks,
        unsafe { &mut *(&raw mut UNITS) },
        unsafe { &mut *(&raw mut ADMISSIONS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        dispatch,
    )
    .map_err(|failure| failure.reason)
    .unwrap();
    let dispatchers = unsafe { (&mut *(&raw mut SET)).write(dispatchers) };
    let entry = unsafe {
        (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
            schedule,
            Execution {
                units,
                room,
                dispatchers,
                binding,
                terminal,
                native,
                permit,
                mapping,
                nest,
                #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
                dispatch_range,
            },
        ))
    };
    unsafe { participation::run_in(dispatchers, binding, entry) }.unwrap()
}

static FRAME: AtomicPtr<u64> = AtomicPtr::new(ptr::null_mut());
static FIRST_SP: AtomicUsize = AtomicUsize::new(0);
static RESUMED_SP: AtomicUsize = AtomicUsize::new(0);
const WORD: u64 = 0x674b_1b52_c87e_3194;
const EXIT: u64 = 0x6186_73fe;

fn sample_stack() -> usize {
    let sp: usize;
    #[cfg(target_arch = "riscv64")]
    unsafe {
        asm!("mv {}, sp", out(reg) sp, options(nostack, nomem))
    }
    #[cfg(target_arch = "x86_64")]
    unsafe {
        asm!("mov {}, rsp", out(reg) sp, options(nostack, nomem, preserves_flags))
    }
    #[cfg(target_arch = "aarch64")]
    unsafe {
        asm!("mov {}, sp", out(reg) sp, options(nostack, nomem, preserves_flags))
    }
    assert!((STACK as usize..(STACK + BYTES) as usize).contains(&sp));
    sp
}

#[inline(never)]
fn unit_entry(current: &mut Current) -> u64 {
    let mut frame = MaybeUninit::<u64>::uninit();
    let word = frame.as_mut_ptr();
    assert!((STACK as usize..(STACK + BYTES - 7) as usize).contains(&word.addr()));
    FIRST_SP.store(sample_stack(), Relaxed);
    FRAME.store(word, Relaxed);
    unsafe { word.write_volatile(WORD) };
    current.yield_now().unwrap();
    RESUMED_SP.store(sample_stack(), Relaxed);
    assert_eq!(FRAME.load(Relaxed), word);
    assert_eq!(unsafe { word.read_volatile() }, WORD);
    EXIT
}

#[inline(never)]
fn prepare_first(
    execution: &'static Execution,
    unit: limen_server::basis::unit::UnitId,
) -> Occupancy {
    let (units, room, dispatchers, terminal) = (
        &execution.units,
        &execution.room,
        execution.dispatchers,
        execution.terminal,
    );
    let participant = room.local_participation(dispatchers).unwrap();
    let held = prepared::prepare(units, room, dispatchers)
        .unwrap()
        .unwrap();
    assert_eq!(held.unit(), unit);
    assert_eq!(dispatchers.pending_preparation(), Ok(Some(held)));
    assert!(FRAME.load(Relaxed).is_null());
    assert_eq!(FIRST_SP.load(Relaxed), 0);
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    assert_eq!(
        prepared::prepare(units, room, dispatchers),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(
        entry::enter(units, room, dispatchers, terminal),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(
        leave::vacate(units, room, dispatchers, held),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(room.begin_detach(participant), Ok(Some(held)));
    assert_eq!(
        room.detach(dispatchers, participant),
        Err(limen_server::basis::room::Error::Busy)
    );
    assert_eq!(
        prepared::enter(units, room, dispatchers, held, terminal),
        Err(occupancy::Error::Busy)
    );
    assert_eq!(FIRST_SP.load(Relaxed), 0);
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    assert_eq!(dispatchers.pending_preparation(), Ok(Some(held)));
    prepared::withdraw(units, room, dispatchers, held).unwrap();
    assert_eq!(dispatchers.pending_preparation(), Ok(None));
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    room.detach(dispatchers, participant).unwrap();
    assert_eq!(native_root(), execution.native);
    participation::attach_in(room, dispatchers, execution.binding).unwrap();

    let first = prepared::prepare(units, room, dispatchers)
        .unwrap()
        .unwrap();
    assert_eq!(first.unit(), unit);
    assert_ne!(first, held);
    assert_eq!(
        prepared::enter(units, room, dispatchers, held, terminal),
        Err(occupancy::Error::Gone)
    );
    assert_eq!(
        prepared::withdraw(units, room, dispatchers, held),
        Err(occupancy::Error::Gone)
    );
    assert_eq!(FIRST_SP.load(Relaxed), 0);
    #[cfg(target_arch = "riscv64")]
    {
        // No individual interrupt source is enabled in this fixture. Turn
        // may mask the global enable temporarily, but cannot qualify entry
        // from an unmasked dispatcher.
        unsafe { asm!("csrsi sstatus, 2", options(nostack)) };
        let refused = prepared::enter(units, room, dispatchers, first, terminal);
        unsafe { asm!("csrci sstatus, 2", options(nostack)) };
        assert_eq!(refused, Err(occupancy::Error::Unsupported));
        assert_eq!(dispatchers.pending_preparation(), Ok(Some(first)));
        assert_eq!(dispatchers.pending_leave(), Ok(None));
        assert_eq!(FIRST_SP.load(Relaxed), 0);
    }
    assert_eq!(
        prepared::enter(units, room, dispatchers, first, terminal),
        Ok(first)
    );
    assert_eq!(
        prepared::enter(units, room, dispatchers, first, terminal),
        Err(occupancy::Error::Gone)
    );
    first
}

fn schedule(execution: &'static Execution) -> ! {
    let Execution {
        units,
        room,
        dispatchers,
        binding,
        terminal,
        native,
        permit,
        mapping,
        nest,
        #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
        dispatch_range,
    } = execution;
    assert_eq!(native_root(), *native);
    participation::attach_in(room, dispatchers, *binding).unwrap();
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    assert_eq!(
        dispatchers.resident_stack_range(),
        Ok(dispatch_range.clone())
    );
    let unit =
        unsafe { create_with_context_permit(units, unit_entry, *binding, *permit, None) }.unwrap();
    assert_eq!(units.context(unit), Ok(Some(mapping.view.context())));
    assert_eq!(units.member(unit), Ok(None));
    admission::submit(units, room, unit).unwrap();
    let first = prepare_first(execution, unit);
    assert_eq!(first.unit(), unit);
    assert_eq!(dispatchers.pending_leave(), Ok(Some(first)));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(RESUMED_SP.load(Relaxed), 0);
    let frame = FRAME.load(Relaxed);
    assert!((STACK as usize..(STACK + BYTES - 7) as usize).contains(&frame.addr()));
    // The Unit is stopped on the exact first departure; no mutable Rust
    // reference to this word crosses that stop, and the original View stays live.
    assert_eq!(unsafe { frame.read_volatile() }, WORD);
    leave::vacate(units, room, dispatchers, first).unwrap();
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Living));
    assert_eq!(native_root(), *native);

    let second = entry::enter(units, room, dispatchers, *terminal)
        .unwrap()
        .unwrap();
    assert_eq!(second.unit(), unit);
    assert_ne!(second, first);
    assert_eq!(dispatchers.pending_leave(), Ok(Some(second)));
    assert_eq!(units.lifecycle(unit), Ok(Lifecycle::Ending));
    assert_ne!(RESUMED_SP.load(Relaxed), 0);
    assert_eq!(
        leave::vacate(units, room, dispatchers, first),
        Err(occupancy::Error::Gone)
    );
    assert_eq!(dispatchers.pending_leave(), Ok(Some(second)));
    assert_eq!(
        ending::finish_end(units, room, unit),
        Err(ending::Error::Busy)
    );
    leave::vacate(units, room, dispatchers, second).unwrap();
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    ending::finish_end(units, room, unit).unwrap();
    assert_eq!(
        units.lifecycle(unit),
        Ok(Lifecycle::Ended(End::Returned { value: EXIT }))
    );
    assert_eq!(units.reap(unit), Ok(End::Returned { value: EXIT }));
    assert_eq!(entry::enter(units, room, dispatchers, *terminal), Ok(None));
    mapping.check_retained(nest);
    assert_eq!(native_root(), *native);
    if let Some(mut console) = treaty::console() {
        #[cfg(target_arch = "aarch64")]
        let _ = writeln!(
            console,
            "M3 AArch64 context lower={:#x} upper={:#x} tcr={:#x}",
            native.ttbr0, native.ttbr1, native.tcr
        );
        let _ = writeln!(
            console,
            "M3 {} private-stack: native={:#x} guard-fault={GUARD:#x} frame={:#x} first-sp={:#x} resumed-sp={:#x} prepared=unentered closed-entry=rejected withdrawal=no-leave dispatches=2 stale-leave=rejected end={EXIT:#x}",
            arch_name(),
            root_number(*native),
            frame.addr(),
            FIRST_SP.load(Relaxed),
            RESUMED_SP.load(Relaxed)
        );
    }
    guest::finish()
}

fn arch_name() -> &'static str {
    #[cfg(target_arch = "riscv64")]
    {
        "RV64"
    }
    #[cfg(target_arch = "x86_64")]
    {
        "x86_64"
    }
    #[cfg(target_arch = "aarch64")]
    {
        "AArch64"
    }
}

fn root_number(native: Native) -> u64 {
    #[cfg(target_arch = "aarch64")]
    {
        native.ttbr0
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        native
    }
}

fn native_root() -> Native {
    #[cfg(target_arch = "riscv64")]
    {
        use metal::memory::mmu::internal::riscv64::context::Context;
        Context::current().unwrap().bits()
    }
    #[cfg(target_arch = "x86_64")]
    {
        use metal::memory::mmu::internal::x86_64::context::Controls;
        unsafe { Controls::current() }.cr3 as u64
    }
    #[cfg(target_arch = "aarch64")]
    {
        unsafe { Native::current() }
    }
}
