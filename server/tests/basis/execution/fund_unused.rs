//! Real rooted Fund coverage is lost after Arm, before the original Meter Start.

#![cfg(target_arch = "riscv64")]

use core::hint::spin_loop;

use super::*;

use crate::{
    basis::room::ChargeSettlement,
    metal::memory::mmu::internal::riscv64::context::Context,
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
    assert!(local.accounting().observed().is_err(), "original Meter armed");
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
        EntryOutcome::Unused(occupancy) if occupancy == original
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
