//! Native TSC-deadline Fund on an actually qualified xAPIC processor.

use core::{
    arch::{asm, naked_asm},
    cell::RefCell,
    fmt::Write,
    mem::MaybeUninit,
    ops::Range,
    time::Duration,
};

use kernel::{
    basis::{
        execution::{Current, Error, Execution, KernelBinding, RuntimeEntry},
        room::{Occupancy, Participants},
        unit::{Stacks, UnitRecord},
    },
    entry::{boot::Boot, hook::Binding},
    metal::{
        chrono::{
            hpet::Hpet,
            treaty::Clock,
            x86_64::{counter::Tsc, description::TscDescription},
        },
        interrupt::{
            treaty::StopSource,
            x86_64::internal::apic::{DeadlineTimer, LocalApic, VectorLease},
        },
        memory::access::treaty::device::DeviceWindow,
        platform::boot::treaty as boot_diagnostic,
        processor::treaty::{Dispatchers, RuntimeTrap},
    },
};
use limen_treaty::model::InternalAddress;
use uefi_fixture::q35;

#[path = "fund_local.rs"]
mod common;
#[path = "../../metal/interrupt/x86_64/prepare.rs"]
mod hardware;

const VECTOR: u8 = 0xf2;

static mut STACKS: Stacks = Stacks::new();
static mut RECORDS: [UnitRecord<KernelBinding>; 2] = [const { UnitRecord::EMPTY }; 2];
static mut PARTICIPANTS: Participants<1> = Participants::new();
static mut DISPATCHERS: Dispatchers<Occupancy, 1> = Dispatchers::new();
static mut EXECUTION: MaybeUninit<Execution> = MaybeUninit::uninit();
static mut RUNTIME: MaybeUninit<RuntimeEntry<Initial>> = MaybeUninit::uninit();
static mut TSC: MaybeUninit<Tsc> = MaybeUninit::uninit();
static mut TIMER: MaybeUninit<StopSource<DeadlineTimer<'static, 'static>>> = MaybeUninit::uninit();

static HOOK: Binding<()> = Binding::new((), common::interrupt);
static TRAP: RuntimeTrap = RuntimeTrap::new(VECTOR, HOOK.entry());

struct Initial {
    major_stack: Range<usize>,
    owner: RefCell<Option<(LocalApic<'static>, VectorLease)>>,
    reference: Hpet,
    complete: fn() -> !,
}

pub fn check(mut boot: Boot<'_>, complete: fn() -> !) -> ! {
    uefi_fixture::check_handoff(&boot, None);
    let description = TscDescription::describe().expect("actual CPUID TSC description");
    writeln!(
        boot_diagnostic::console().expect("native diagnostic console"),
        "TSC description: {description:?}; deadline={}",
        core::arch::x86_64::__cpuid(1).ecx & (1 << 24) != 0
    )
    .unwrap();
    let tsc = unsafe { Tsc::admit(description) }.expect("qualified invariant TSC and frequency");
    unsafe { (&mut *(&raw mut TSC)).write(tsc) };

    // The independent HPET is an actual reference, not the stop source.
    let description = boot.acpi().unwrap().hpet().unwrap().expect("original HPET");
    let range = description.registers();
    let window =
        unsafe { DeviceWindow::admit(range, InternalAddress::new(range.start().get())) }.unwrap();
    let reference = unsafe { Hpet::prepare(description, window) }
        .unwrap_or_else(|(_, reason)| panic!("HPET preparation: {reason:?}"))
        .start()
        .unwrap_or_else(|(_, reason)| panic!("HPET start: {reason:?}"));

    let mut window = q35::local_window(&boot);
    unsafe { hardware::prepare(&mut window) };
    let mut owner = q35::local_controller(&boot, window);
    assert_eq!(
        owner.deadline_supported(),
        Ok(true),
        "real TSC-deadline required"
    );
    unsafe { owner.retire_inherited_timer() }.unwrap();
    let vector = owner.reserve_vector(VECTOR).unwrap();
    let initial = Initial {
        major_stack: boot.stack_range(),
        owner: RefCell::new(Some((owner, vector))),
        reference,
        complete,
    };
    let execution = Execution::new(
        boot.take_major().expect("original major"),
        boot.terminal(),
        unsafe { &mut *(&raw mut STACKS) },
        unsafe { &mut *(&raw mut RECORDS) },
        unsafe { &mut *(&raw mut PARTICIPANTS) },
        unsafe { &mut *(&raw mut DISPATCHERS) },
    )
    .map_err(|failure| failure.reason)
    .expect("original execution materials");
    let execution = unsafe { (&mut *(&raw mut EXECUTION)).write(execution) };
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(schedule, initial)) };
    assert_eq!(execution.attach(), Err(Error::Unsupported));
    unsafe { execution.run(entry) }.expect("resident dispatcher")
}

fn schedule(initial: &'static Initial) -> ! {
    let stack: usize;
    unsafe { asm!("mov {}, rsp", out(reg) stack, options(nomem, nostack)) };
    assert!(!initial.major_stack.contains(&stack));
    let execution = unsafe { (&*(&raw const EXECUTION)).assume_init_ref() };
    let tsc = unsafe { (&*(&raw const TSC)).assume_init_ref() };
    check_rate(tsc.clock(), initial.reference.clock());
    let (owner, vector) = initial
        .owner
        .borrow_mut()
        .take()
        .expect("original APIC lease");
    unsafe { TRAP.install() }.unwrap();
    let timer = unsafe { DeadlineTimer::admit(owner, vector, tsc) }
        .unwrap_or_else(|(_, _, reason)| panic!("TSC-deadline admission: {reason:?}"));
    let timer = unsafe { (&mut *(&raw mut TIMER)).write(StopSource::new(timer)) };
    common::run(
        execution,
        tsc.clock(),
        timer,
        common::Scenario {
            span: (&raw const limen_test_x86_fund_begin).addr()
                ..(&raw const limen_test_x86_fund_end).addr(),
            work,
            rate_error_hertz: tsc.clock().frequency().get().div_ceil(100),
            wait_receipt,
            marker: "PASS x86-fund-stop budget-stop=1 resumed=1 charges=2 idle-receipt=1\n",
            complete: initial.complete,
        },
    )
}

/// Reject grossly inconsistent virtual CPUID frequency data before a Fund
/// is admitted. This observed cross-check is not a physical timing bound.
fn check_rate(clock: &Clock, reference: &Clock) {
    let first_before = reference.sample().unwrap();
    let first = clock.sample().unwrap();
    let first_after = reference.sample().unwrap();
    for _ in 0..2_000_000 {
        let last_before = reference.sample().unwrap();
        let lower = last_before.elapsed_since(first_after).unwrap();
        if lower >= Duration::from_millis(100) {
            let last = clock.sample().unwrap();
            let last_after = reference.sample().unwrap();
            let upper = last_after.elapsed_since(first_before).unwrap();
            let observed = last.elapsed_since(first).unwrap();
            assert!(upper - lower <= Duration::from_millis(10));
            // This is an observation against HPET, not a certificate of
            // future continuity or an elapsed/charged stop bound.
            assert!(observed >= lower * 99 / 100 && observed <= upper * 101 / 100);
            let mut console = boot_diagnostic::console().expect("native diagnostic console");
            writeln!(
                console,
                "PASS x86-tsc-rate nominal-hz={} hpet-lower-ns={} hpet-upper-ns={} tsc-ns={}",
                clock.frequency(),
                lower.as_nanos(),
                upper.as_nanos(),
                observed.as_nanos()
            )
            .unwrap();
            return;
        }
        core::hint::spin_loop();
    }
    panic!("independent HPET did not advance");
}

unsafe extern "C" {
    static limen_test_x86_fund_begin: u8;
    static limen_test_x86_fund_end: u8;
}

fn work(current: &mut Current) -> u64 {
    common::work(current, budget_span)
}

#[unsafe(naked)]
unsafe extern "C" fn budget_span(finish: *const u8, limit: u64) {
    // UEFI x86_64 uses the Win64 ABI. Preserve the limit before RDTSC.
    naked_asm!(
        "mov r9, rdx",
        ".global limen_test_x86_fund_begin",
        "limen_test_x86_fund_begin:",
        "sti",
        "2: cmp byte ptr [rcx], 0",
        "jne 3f",
        "rdtsc",
        "shl rdx, 32",
        "or rax, rdx",
        "cmp rax, r9",
        "jb 2b",
        "cli",
        "ud2",
        "3: cli",
        ".global limen_test_x86_fund_end",
        "limen_test_x86_fund_end:",
        "ret",
    );
}

unsafe fn wait_receipt(interrupts: *const u8, limit: u64) {
    unsafe {
        asm!(
            "sti",
            "2: cmp byte ptr [{interrupts}], 2",
            "jae 3f",
            "rdtsc",
            "shl rdx, 32",
            "or rax, rdx",
            "cmp rax, {limit}",
            "jb 2b",
            "3: cli",
            interrupts = in(reg) interrupts,
            limit = in(reg) limit,
            out("rax") _,
            out("rdx") _,
            options(nostack),
        );
    }
}
