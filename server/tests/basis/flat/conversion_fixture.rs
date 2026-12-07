//! Shared setup and exact-receipt checks for native Flat conversion workloads.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cell::{CareMode, CarePhase, CellStorage, UseStorage},
        flat::{
            CareReceipt, CareRequest, CareRequestState, CareResult, ConversionSource, Flat,
            FlatPermit, HeldAt,
        },
        pend::HoldingAccess,
    },
    metal::sync::treaty::TurnMode::Fast,
};

pub(super) type Control = HoldingAccess<FlatPermit>;
pub(super) fn begin_maintenance(
    flat: &Flat,
    held: HeldAt,
    controls: [Control; 2],
    slot: &'static CareRequest,
) -> ConversionSource {
    let [control, successor] = controls;
    let request = flat
        .prepare_maintenance(
            held,
            CareMode::ReadOnly,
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
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { flat.advance_maintenance(source.held, source.round, Fast) },
        Ok(CarePhase::Quiescent { after: None })
    );
}

pub(super) fn converted(source: ConversionSource, taken_over: bool) {
    let expected = CareReceipt {
        held: source.held,
        round: source.round,
        after: source.after,
        result: CareResult::Converted,
        taken_over,
    };
    assert_eq!(
        source.request.observe(),
        Ok(CareRequestState::Done(expected))
    );
    source.request.acknowledge(expected).unwrap();
}

pub(super) fn cell_slots<const N: usize>(
    stores: &'static mut [UseStorage<1>; N],
    slots: &'static mut [MaybeUninit<CellStorage>; N],
) -> [&'static CellStorage; N] {
    let mut pairs = stores.into_iter().zip(slots);
    core::array::from_fn(|_| {
        let (storage, slot) = pairs.next().unwrap();
        &*slot.write(CellStorage::for_ordinary(storage).unwrap())
    })
}
