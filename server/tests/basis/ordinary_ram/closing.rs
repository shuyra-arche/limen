//! One-shot native fixture for closing a shared Cell's actual disposition.
//! The original byte grants stay live until their independent owners settle.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{CageStorage, CloseProgress, Published},
        cell::{CellId, CellObject, CellReturn},
        flat::{
            FlatObjectSlot, FlatPermit, FlatRight, FlatStorage, HoldingOperation, HoldingRequest,
            HoldingResult, RetirementProgress, SlotStorage,
        },
        pend::{HoldingSlot, PendPool, RootSupply},
    },
    utils::sync::treaty::TurnMode::Fast,
};
use {
    limen_treaty::model::PageOffset,
    metal::model::{PageCount, PageSize},
};

#[path = "../flat/native_authority.rs"]
mod flat_authority;

// Close the actual disposition while the original physical grants remain
// live. Revoking those Pends instead would test a different gate.
#[inline(never)]
pub(crate) fn close_shared(
    object: &Published<CellObject>,
    cell: CellId,
    returning: &'static CellReturn,
    pages: PageCount,
    granule: PageSize,
    flat_supply: &'static PendPool<FlatPermit>,
) {
    static HOME: CageStorage = CageStorage::new();
    static OBJECT: FlatObjectSlot = FlatObjectSlot::new();
    static HOLD: HoldingSlot<FlatPermit> = HoldingSlot::new();
    static RELEASE: HoldingSlot<FlatPermit> = HoldingSlot::new();
    static REQUEST: HoldingRequest = HoldingRequest::new();
    static mut HOLDINGS: SlotStorage<1> = SlotStorage::new();
    static mut SLOT: MaybeUninit<FlatStorage> = MaybeUninit::uninit();
    let slot = unsafe {
        (&mut *(&raw mut SLOT)).write(FlatStorage::new(&mut *(&raw mut HOLDINGS)).unwrap())
    };
    let home = HOME.create().unwrap();
    let at = PageOffset::new(0);
    let window = at
        .range(limen_treaty::model::PageCount::new(pages.get()))
        .unwrap();
    let (flat, issuer, publication) = slot
        .publish_in(home.directory(), &OBJECT, pages, granule, Fast)
        .unwrap();
    let (hold, _) = issuer
        .issue(
            &flat,
            RootSupply::new(flat_supply, &HOLD),
            window,
            FlatRight::Hold,
            Fast,
        )
        .unwrap();
    let (release, _) = issuer
        .issue(
            &flat,
            RootSupply::new(flat_supply, &RELEASE),
            window,
            FlatRight::Release,
            Fast,
        )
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
    flat.release(held, returning, release, ticket, Fast)
        .unwrap();
    let receipt = ticket.receipt().unwrap().unwrap();
    assert_eq!(receipt.result, HoldingResult::Released { held, cell });
    ticket.acknowledge(receipt).unwrap();
    assert_eq!(returning.reservation(), Ok(None));
    assert_eq!(returning.observe(), Ok(Some(cell)));
    hold.release().unwrap();
    release.release().unwrap();
    flat_authority::root(flat_supply, &publication, hold.pend_id())
        .reclaim(Fast)
        .unwrap();
    flat_authority::root(flat_supply, &publication, release.pend_id())
        .reclaim(Fast)
        .unwrap();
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
