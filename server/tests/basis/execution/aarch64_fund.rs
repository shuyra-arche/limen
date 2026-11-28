//! Fund through the actual Arm virtual comparator and original GIC reception.

use core::{
    arch::{asm, naked_asm},
    mem::MaybeUninit,
};

use kernel::{
    basis::execution::Current,
    entry::{boot::Boot, hook::Binding},
    metal::{
        interrupt::{
            aarch64::{
                gic::{cpu_interface::CpuInterface, redistributor::input::Ppi},
                timer::{LocalTimer, VirtualTimer},
            },
            treaty::StopSource,
        },
        processor::treaty::RuntimeTrap,
    },
};

#[path = "aarch64_timer.rs"]
mod setup;

#[path = "fund_local.rs"]
mod common;

static mut PPI: MaybeUninit<Ppi<'static, 'static>> = MaybeUninit::uninit();
static mut RECEIVER: MaybeUninit<CpuInterface<'static>> = MaybeUninit::uninit();
static mut TIMER: MaybeUninit<StopSource<LocalTimer<'static, 'static, 'static>>> =
    MaybeUninit::uninit();
static HOOK: Binding<()> = Binding::new((), common::interrupt);
static VECTORS: RuntimeTrap = RuntimeTrap::new(HOOK.entry());

pub fn check(boot: Boot<'_>, complete: fn() -> !) -> ! {
    setup::run(boot, schedule, complete)
}

fn schedule(
    setup::Prepared {
        execution,
        counter,
        description,
        receiver,
        ppi,
        distributor: _distributor,
        control,
        complete,
    }: setup::Prepared,
) -> ! {
    assert_ne!(control & (1 << 6), 0);
    // Keep both original owners and the Distributor mapping resident.
    // The original Fund is not detached at guest completion.
    let receiver = unsafe { (&mut *(&raw mut RECEIVER)).write(receiver) };
    let ppi = unsafe { (&mut *(&raw mut PPI)).write(ppi) };
    receiver.prepare_ppi(ppi).unwrap();
    let comparator = unsafe { VirtualTimer::admit(description, counter, ppi) }.unwrap();
    let timer = LocalTimer::bind(comparator, receiver)
        .unwrap_or_else(|(_, _, error)| panic!("original timer route: {error:?}"));
    let timer = unsafe { (&mut *(&raw mut TIMER)).write(StopSource::new(timer)) };
    unsafe { VECTORS.install() }.unwrap();
    common::run(
        execution,
        counter.clock(),
        timer,
        common::Scenario {
            span: (&raw const limen_test_arm_fund_begin).addr()
                ..(&raw const limen_test_arm_fund_end).addr(),
            work,
            rate_error_hertz: 0,
            wait_receipt,
            marker: "PASS arm-fund-stop budget-stop=1 resumed=1 charges=2 idle-receipt=1\n",
            complete,
        },
    )
}

unsafe extern "C" {
    static limen_test_arm_fund_begin: u8;
    static limen_test_arm_fund_end: u8;
}

fn work(current: &mut Current) -> u64 {
    common::work(current, budget_span)
}

#[unsafe(naked)]
unsafe extern "C" fn budget_span(finish: *const u8, limit: u64) {
    naked_asm!(
        ".global limen_test_arm_fund_begin",
        "limen_test_arm_fund_begin:",
        "msr daifclr, #2",
        "isb",
        "2: ldarb w8, [x0]",
        "cbnz w8, 3f",
        "mrs x8, CNTVCT_EL0",
        "cmp x8, x1",
        "b.lo 2b",
        "msr daifset, #2",
        "brk #0",
        "3: msr daifset, #2",
        "isb",
        ".global limen_test_arm_fund_end",
        "limen_test_arm_fund_end:",
        "ret",
    );
}

unsafe fn wait_receipt(interrupts: *const u8, limit: u64) {
    unsafe {
        asm!(
            "msr daifclr, #2",
            "isb",
            "2: ldarb w8, [{interrupts}]",
            "cmp w8, #2",
            "b.hs 3f",
            "mrs x8, CNTVCT_EL0",
            "cmp x8, {limit}",
            "b.lo 2b",
            "3: msr daifset, #2",
            "isb",
            interrupts = in(reg) interrupts,
            limit = in(reg) limit,
            out("x8") _,
            options(nostack),
        );
    }
}
