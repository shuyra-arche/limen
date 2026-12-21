//! Shared setup and exact-receipt checks for native Flat conversion workloads.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        care::{CareMode, CarePhase, CareReceipt, CareRequest, CareRequestState, CareResult},
        hold::{ConversionSource, Flat, FlatPermit, HeldAt},
        material::{CellStorage, grip},
        pend::HoldingAccess,
    },
    utils::sync::treaty::TurnMode::Fast,
};

pub(super) type Control = HoldingAccess<FlatPermit>;
pub(super) fn begin_maintenance(
    flat: &Flat,
    held: HeldAt,
    controls: [Control; 2],
    slot: &'static CareRequest,
) -> ConversionSource {
    let [control, successor] = controls;
    let request = slot
        .prepare(
            flat,
            held,
            CareMode::ReadOnly,
            control,
            successor.reference(),
            Fast,
        )
        .unwrap();
    request.accept(flat, held, successor, Fast).unwrap();
    let round = request.begin(flat, held, control, Fast).unwrap();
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
        unsafe { source.round.advance(flat, source.held, Fast) },
        Ok(CarePhase::Synchronizing { after: None })
    );
    assert_eq!(
        unsafe { source.round.advance(flat, source.held, Fast) },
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
    stores: &'static mut [grip::Pool<1>; N],
    slots: &'static mut [MaybeUninit<CellStorage>; N],
) -> [&'static CellStorage; N] {
    let mut pairs = stores.into_iter().zip(slots);
    core::array::from_fn(|_| {
        let (storage, slot) = pairs.next().unwrap();
        &*slot.write(CellStorage::for_general(storage).unwrap())
    })
}
