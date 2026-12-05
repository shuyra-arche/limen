//! One-shot native fixture for closing a shared Cell's actual disposition.
//! The original byte grants stay live until their independent owners settle.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{CageStorage, CloseProgress, Published},
        cell::{CellId, CellObject, CellReturn},
        flat::{
            FlatObjectSlot, FlatPermit, FlatRight, FlatSlot, HoldingOperation, HoldingRequest,
            HoldingResult, HoldingStorage, RetirementProgress,
        },
        pend::DirectSlot,
    },
    metal::sync::treaty::TurnMode::Fast,
};
use limen_treaty::model::{PageCount, PageOffset, PageSize};

// Close actual Cell disposition while its original Projection remains
// accepted. Revoking the physical Pend instead would test a different gate.
#[inline(never)]
pub(crate) fn close_shared(
    object: &Published<CellObject>,
    cell: CellId,
    returning: &'static CellReturn,
    pages: PageCount,
    granule: PageSize,
) {
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: FlatObjectSlot = FlatObjectSlot::new();
    static HOLD: DirectSlot<FlatPermit> = DirectSlot::new();
    static RELEASE: DirectSlot<FlatPermit> = DirectSlot::new();
    static REQUEST: HoldingRequest = HoldingRequest::new();
    static mut HOLDINGS: HoldingStorage<1> = HoldingStorage::new();
    static mut SLOT: MaybeUninit<FlatSlot> = MaybeUninit::uninit();
    let slot =
        unsafe { (&mut *(&raw mut SLOT)).write(FlatSlot::new(&mut *(&raw mut HOLDINGS)).unwrap()) };
    let home = HOME.create().unwrap();
    let at = PageOffset::new(0);
    let window = at.range(pages).unwrap();
    let (flat, issuer, _) = slot
        .publish_in(
            home.directory(),
            &OBJECT,
            pages,
            granule,
            Fast,
        )
        .unwrap();
    let (hold, _) = issuer
        .issue(&flat, &HOLD, window, FlatRight::Hold, Fast)
        .unwrap();
    let (release, _) = issuer
        .issue(&flat, &RELEASE, window, FlatRight::Release, Fast)
        .unwrap();
    let ticket = REQUEST
        .prepare(
            HoldingOperation::HoldShared {
                target: flat.id(),
                at,
                hold: hold.reference(),
                publication: object.publication_id(),
                cell,
            },
            Fast,
        )
        .unwrap();
    let held = flat
        .hold_shared(at, object, cell, hold, ticket, Fast)
        .unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Held(held));
    ticket.acknowledge(receipt).unwrap();
    let ticket = REQUEST
        .prepare(
            HoldingOperation::Release {
                source: held,
                release: release.reference(),
                receiver: returning,
            },
            Fast,
        )
        .unwrap();
    flat.release(held, returning, release, ticket, Fast).unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Released { held, cell });
    ticket.acknowledge(receipt).unwrap();
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(returning.observe(), Ok(Some(cell)));
    hold.release().unwrap();
    release.release().unwrap();
    HOLD.reclaim(hold.pend_id(), Fast).unwrap();
    RELEASE.reclaim(release.pend_id(), Fast).unwrap();
    home.begin_close().unwrap();
    assert!((0..32).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
    let returned = OBJECT.returned().unwrap().unwrap();
    let (original, delete) = returned.take().unwrap().into_parts();
    assert_eq!(original.id(), flat.id());
    returned.retire(Fast).unwrap();
    original.begin_delete(delete, Fast).unwrap();
    assert_eq!(
        flat.advance_retirement(delete, Fast),
        Ok(RetirementProgress::Retired)
    );
    delete
        .acknowledge(delete.receipt().unwrap().unwrap(), Fast)
        .unwrap();
}
