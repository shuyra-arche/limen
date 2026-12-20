//! Real rooted Fund coverage is lost after Arm, before the original Meter Start.

#![cfg(target_arch = "riscv64")]

use core::hint::spin_loop;

use super::*;

use {
    crate::basis::room::ChargeSettlement, metal::memory::mmu::internal::riscv64::context::Context,
};

/// Exercise the owner-local boundary without making staged entry public in
/// the production image or substituting either native timing source.
pub fn expire_before_start<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
) -> ChargeSettlement {
    let root = Context::current().unwrap();
    assert_ne!(root, Context::BARE);
    let (local, prepared) = prepare_funded(units, room, dispatchers, terminal, fund, sign)
        .unwrap()
        .unwrap();
    let original = prepared.occupancy;
    assert!(prepared.native.is_some());
    assert!(
        local.accounting().observed().is_err(),
        "original Meter armed"
    );
    room.state
        .acquire(|room| room.check_funded(fund, original))
        .unwrap()
        .unwrap();
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    assert!(matches!(
        enter_funded(units, room, dispatchers, terminal, fund, sign),
        Err(FundError::Execution(Error::Busy))
    ));

    let (clock, count) = {
        let mut timer = local.accounting().timer().unwrap();
        let deadline = timer.coverage().unwrap();
        let clock = sign.clock;
        (clock, clock.count_for(deadline).unwrap())
    };
    let until = clock.sample().unwrap().count() + clock.frequency().get() / 2;
    assert!(count < until);
    // Wait outside the Turn with SIE still masked. Native TIME crosses the
    // actual programmed Sstc deadline; no Meter or guest mutation intervenes.
    loop {
        let now = clock.sample().unwrap().count();
        assert!(now < until);
        if now >= count {
            break;
        }
        spin_loop();
    }
    assert_eq!(Context::current(), Some(root));
    assert!(matches!(
        prepared.enter(&local),
        Ok(EntryOutcome::Unused(occupancy)) if occupancy == original
    ));
    assert_eq!(dispatchers.pending_leave(), Ok(Some(original)));
    assert!(local.stopped().unwrap().unused());
    assert_eq!(Context::current(), Some(root));

    let result = vacate_funded(units, room, dispatchers, fund, original).unwrap();
    assert_eq!(result.occupancy, original);
    assert_eq!(result.evidence.maximum, core::time::Duration::ZERO);
    assert_eq!(result.evidence.minimum, core::time::Duration::ZERO);
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    assert_eq!(
        vacate_funded(units, room, dispatchers, fund, original),
        Err(FundError::Execution(Error::Gone))
    );
    result
}

use {
    crate::basis::material::table::CellPage,
    metal::memory::mmu::internal::{QualifiedRoot, SharedInstallation},
};

// Witness one exact native target for the charged preparation. No Unit is
// admitted to execute on that target, and SIE stays masked while it is held.
pub struct Target {
    pub root: QualifiedRoot<CellPage>,
    pub native: Context,
    pub witness: u64,
    pub kernel_word: u64,
    pub address: usize,
}

/// The preparation can lose its entry margin on K, or the original native
/// comparator can become pending on T before the dispatcher restores K.
pub enum Exhaustion {
    NearDeadline,
    PendingOnTarget,
}

/// Start the original Meter before any target-root preparation, verify the
/// actual physical transition, and settle after the original root is restored.
///
/// # Safety
/// The two exact trees give continuous, permission-compatible mappings for
/// this dispatcher, its tables, data and receiver. The K publisher holds its
/// original peer unchanged until this operation returns. The fixture keeps
/// the native source valid and the masked preparation within its test bounds.
pub unsafe fn deny_after_root_switch<const N: usize>(
    units: &'static UnitPool,
    room: &'static Room,
    dispatchers: &DispatchSet<Occupancy>,
    terminal: Terminal,
    fund: FundId,
    sign: &Sign<'_, N, Occupancy>,
    origin: &mut SharedInstallation<'_, '_, '_>,
    target: Target,
    exhaustion: Exhaustion,
) -> (ChargeSettlement, QualifiedRoot<CellPage>) {
    let kernel = Context::current().unwrap();
    let Target {
        root,
        native,
        witness,
        kernel_word,
        address,
    } = target;
    assert_ne!(kernel, Context::BARE);
    assert_ne!(kernel, native);
    assert_eq!(
        unsafe { (address as *const u64).read_volatile() },
        kernel_word
    );
    let clock = sign.clock;
    let requested = clock.sample().unwrap().count();
    let (local, prepared) = prepare_funded(units, room, dispatchers, terminal, fund, sign)
        .unwrap_or_else(|error| {
            panic!(
                "root switch preparation at {requested}..{} with comparison {} failed: {error:?}",
                clock.sample().unwrap().count(),
                sstc_comparison(),
            )
        })
        .expect("root switch requires the original funded Unit");
    let original = prepared.occupancy;
    assert!(!supervisor_timer_pending());
    let armed_count = {
        let mut timer = local.accounting().timer().unwrap();
        clock.count_for(timer.coverage().unwrap()).unwrap()
    };
    let measuring = prepared.start_meter(&local).unwrap();
    assert_eq!(local.accounting().observed(), Ok(Some(original)));
    assert_eq!(sstc_comparison(), armed_count);

    let mut alternate =
        unsafe { origin.bind_funded_successor_for_verification(root, TurnMode::Fast) }
            .map_err(|(_, error)| error)
            .unwrap();
    unsafe { alternate.install() }.unwrap();
    assert_eq!(Context::current(), Some(native));
    assert_eq!(unsafe { (address as *const u64).read_volatile() }, witness);
    let appeared = clock.sample().unwrap();
    assert!(
        appeared.count() < armed_count,
        "target requested at {requested}, installed at {} with original comparison {armed_count}",
        appeared.count()
    );
    assert_eq!(sstc_comparison(), armed_count);
    assert_eq!(local.accounting().observed(), Ok(Some(original)));
    // Neither attempt can publish a Leave on the actual T hardware root.
    // A real native root is still not the original protected Fund source.
    assert_eq!(measuring.0.check_entry(), Err(Error::Protection));
    let measuring = match measuring.enter(&local) {
        Err((Error::Protection, original)) => original,
        _ => panic!("an un-restored target cannot admit a Unit or publish Leave"),
    };
    assert_eq!(local.stopped().map(|leave| leave.occupancy()), None);
    assert!(matches!(
        vacate_funded(units, room, dispatchers, fund, original),
        Err(FundError::Execution(Error::Protection | Error::Unsupported))
    ));
    // Keep a positive native interval attributable to real target
    // preparation. It stays well inside the same measured coverage.
    let minimum = clock.frequency().get() / 1_000;
    while clock.sample().unwrap().count() < appeared.count() + minimum {
        spin_loop();
    }
    match exhaustion {
        Exhaustion::NearDeadline => {
            let observed = clock.sample().unwrap().count();
            assert!(
                observed < armed_count,
                "target appeared at {}, observed {observed}, armed for {armed_count}",
                appeared.count()
            );
            assert!(!supervisor_timer_pending());
        }
        Exhaustion::PendingOnTarget => {
            let until = armed_count + clock.frequency().get() / 4;
            while !supervisor_timer_pending() {
                assert!(clock.sample().unwrap().count() < until);
                spin_loop();
            }
            assert_eq!(Context::current(), Some(native));
            assert!(clock.sample().unwrap().count() >= armed_count);
            assert_eq!(sstc_comparison(), armed_count);
            assert_eq!(local.accounting().observed(), Ok(Some(original)));
            assert_eq!(dispatchers.pending_leave(), Ok(None));
        }
    }
    unsafe { alternate.restore() }.unwrap();
    assert_eq!(Context::current(), Some(kernel));
    assert_eq!(sstc_comparison(), armed_count);
    assert_eq!(
        unsafe { (address as *const u64).read_volatile() },
        kernel_word
    );
    let root = alternate
        .detach(TurnMode::Fast)
        .map_err(|(_, error)| error)
        .unwrap();
    assert!(origin.synchronize().unwrap());
    assert_eq!(local.accounting().observed(), Ok(Some(original)));
    assert_eq!(dispatchers.pending_leave(), Ok(None));
    // The original qualification is valid again, independently of time.
    assert_eq!(measuring.0.check_entry(), Ok(()));

    match exhaustion {
        Exhaustion::NearDeadline => {
            // Leave enough time for a bounded rejection, not enough for
            // the appointed Start tail. Do not renew the comparison.
            let late = armed_count - clock.frequency().get() / 200;
            assert!(clock.sample().unwrap().count() < late);
            while clock.sample().unwrap().count() < late {
                spin_loop();
            }
        }
        Exhaustion::PendingOnTarget => assert!(supervisor_timer_pending()),
    }
    // Both samples are inside the original live Meter, spanning T work
    // and K restoration. Compare conservative bounds from the same clock.
    let before_denial = clock.sample().unwrap();
    let restoration = local
        .accounting()
        .qualification()
        .unwrap()
        .timing
        .measure(appeared, before_denial)
        .unwrap();
    assert!(matches!(
        measuring.enter(&local),
        Ok(EntryOutcome::PreparationDenied(occupancy, Error::Timing)) if occupancy == original
    ));
    assert_eq!(dispatchers.pending_leave(), Ok(Some(original)));
    assert!(local.stopped().unwrap().preparation_denied());
    let settlement = vacate_funded(units, room, dispatchers, fund, original).unwrap();
    assert_eq!(settlement.occupancy, original);
    assert!(settlement.evidence.minimum >= restoration.minimum);
    assert_eq!(
        vacate_funded(units, room, dispatchers, fund, original),
        Err(FundError::Execution(Error::Gone))
    );
    if matches!(exhaustion, Exhaustion::PendingOnTarget) {
        metal::boot::treaty::write(
            "PASS funded-entry-gate false-on-t=1 true-after-k-restore=1 original-expiry-paid=1\n",
        );
    }
    (settlement, root)
}

fn sstc_comparison() -> u64 {
    let count: u64;
    unsafe { core::arch::asm!("csrr {}, 0x14d", out(reg) count, options(nostack, nomem)) };
    count
}

fn supervisor_timer_pending() -> bool {
    let pending: usize;
    unsafe { core::arch::asm!("csrr {}, sip", out(reg) pending, options(nostack, nomem)) };
    pending & (1 << 5) != 0
}
