//! Kernel sources linked by the native verification images.
#![no_std]
#![cfg_attr(
    all(limen_target, any(target_arch = "riscv64", target_arch = "aarch64")),
    feature(fn_align)
)]

macro_rules! native_fixture {
    ($module:item) => {
        #[cfg(limen_target)]
        $module
    };
}

#[path = "../../src/basis/mod.rs"]
pub mod basis;
#[path = "../../src/cross/mod.rs"]
pub mod cross;
#[path = "../../src/entry/mod.rs"]
pub mod entry;
#[path = "../../src/metal/mod.rs"]
pub mod metal;

#[cfg(limen_target)]
#[path = "../../tests/basis/nest/mod.rs"]
pub mod verification;

// Evidence-only setup: executed before all measured intervals.
#[cfg(limen_target)]
pub type CopyCostOwner<const N: usize> = basis::copy::QueueOwner<N>;
#[cfg(limen_target)]
type PublishedCostQueue<const N: usize> = basis::copy::PublishedQueue<N>;

#[cfg(limen_target)]
pub fn copy_cost_publish<const N: usize>(
    owner: CopyCostOwner<N>,
    home: basis::cage::Directory<'_>,
    object: &'static basis::cage::ObjectSlot<CopyCostOwner<N>>,
    supply: basis::pend::RootSupply<basis::copy::Permit>,
) -> (
    PublishedCostQueue<N>,
    basis::pend::HoldingAccess<basis::copy::Permit>,
) {
    use basis::copy::Rights;
    use metal::sync::treaty::TurnMode::Slow;
    let (owner, permit, _) = owner.publish_in(home, object, Rights::ALL, supply, Slow).map_err(|(_, error)| error).unwrap();
    (owner, permit)
}
