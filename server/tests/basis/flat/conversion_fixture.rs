//! Shared setup and exact-receipt checks for native Flat conversion workloads.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cell::{AccessStorage, CellSlot, MaintenanceMode, MaintenancePhase},
        flat::{
            ConversionSource, Flat, FlatIssuer, FlatPermit, FlatRight, HeldAt, MaintenanceReceipt,
            MaintenanceRequest, MaintenanceRequestState, MaintenanceResult,
        },
        pend::{DirectSlot, HoldingAccess},
    },
    metal::sync::treaty::TurnMode::Fast,
};
use limen_treaty::model::PageRange;

pub(super) type Control = HoldingAccess<FlatPermit>;
pub(super) fn grant(
    flat: &Flat,
    issuer: &FlatIssuer,
    window: PageRange,
    role: FlatRight,
    slot: &'static DirectSlot<FlatPermit>,
) -> Control {
    issuer.issue(flat, slot, window, role, Fast).unwrap().0
}

pub(super) fn begin_maintenance(
    flat: &Flat,
    held: HeldAt,
    controls: [Control; 2],
    slot: &'static MaintenanceRequest,
) -> ConversionSource {
    let [control, successor] = controls;
    let request = flat
        .prepare_maintenance(
            held,
            MaintenanceMode::ReadOnly,
            control,
            successor.reference(),
            slot,
            Fast,
        )
        .unwrap();
    flat.accept_maintenance(held, request, successor, Fast)
        .unwrap();
    let round = flat
        .begin_maintenance(held, request, control, Fast)
        .unwrap();
    ConversionSource {
        held,
        round,
        after: None,
        request,
        control,
    }
}

/// The guest must own all users of the physical range and complete any prior drain.
pub(super) unsafe fn quiesce(flat: &Flat, source: ConversionSource) {
    assert_eq!(
        unsafe { flat.advance_maintenance(source.held, source.round, Fast) },
        Ok(MaintenancePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(source.held, source.round, Fast) },
        Ok(MaintenancePhase::Quiescent { after: None })
    );
}

pub(super) fn converted(source: ConversionSource, taken_over: bool) {
    let expected = MaintenanceReceipt {
        held: source.held,
        round: source.round,
        after: source.after,
        result: MaintenanceResult::Converted,
        taken_over,
    };
    assert_eq!(
        source.request.observe(),
        Ok(MaintenanceRequestState::Done(expected))
    );
    source.request.acknowledge(expected).unwrap();
}

pub(super) fn cell_slots<const N: usize>(
    stores: &'static mut [AccessStorage<1>; N],
    slots: &'static mut [MaybeUninit<CellSlot>; N],
) -> [&'static CellSlot; N] {
    let mut pairs = stores.into_iter().zip(slots);
    core::array::from_fn(|_| {
        let (storage, slot) = pairs.next().unwrap();
        &*slot.write(CellSlot::for_ordinary(storage).unwrap())
    })
}
