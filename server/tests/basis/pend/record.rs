use super::*;
use crate::basis::pend::{HoldingSlot, PendId, PendPool};
use core::num::NonZeroU64;

#[test]
fn identity_and_locator_retain_their_compact_layout() {
    use core::mem::size_of;

    assert_eq!(size_of::<PendId>(), size_of::<(usize, NonZeroU64)>());
    assert_eq!(size_of::<Option<PendId>>(), size_of::<PendId>());
    assert_eq!(
        size_of::<PendLocator>(),
        size_of::<(usize, (u32, u32), NonZeroU64)>()
    );
    assert_eq!(size_of::<Option<PendLocator>>(), size_of::<PendLocator>());
}

#[test]
fn shared_supply_and_weak_location_are_send_and_sync() {
    fn check<T: Send + Sync>() {}

    check::<PendLocator>();
    check::<PendPool<u8>>();
    check::<HoldingSlot<u8>>();
}
