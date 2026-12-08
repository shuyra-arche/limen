//! An installed ordinary View prevents local withdrawal without changing the Deck.
use super::*;
use limen_server::basis::{
    cage::{CageOwner, ObjectProgress, Published},
    cell::{self, CellId, CellObject, Rights, UseReceiver, UseStorage},
    nest::{DeckPermit, Placement, ViewProgress},
    pend::HoldingAccess,
};
use limen_treaty::model::{ByteOffset, ByteRange};

pub(super) const ADDRESS: u64 = ALIAS + PAGE;
pub(super) const VALUE: u64 = 0x721b_042d;

#[inline(never)]
pub(super) fn check(
    owner: &mut Custody<'_, '_>,
    tree: &Tree<'_>,
    boot: &Boot<'_>,
    range: PhysicalRange,
    supply: &'static PendPool<CellPermit>,
    context_supply: &'static PendPool<DeckPermit>,
) {
    static CLOSE: DeckClose = DeckClose::new();
    static ADMIN: HoldingSlot<DeckPermit> = HoldingSlot::new();
    static FIRST: HoldingSlot<CellPermit> = HoldingSlot::new();
    static SECOND: HoldingSlot<CellPermit> = HoldingSlot::new();
    static PRIMARY: UseReceiver = UseReceiver::new();
    static PEER: UseReceiver = UseReceiver::new();
    static mut ACCESSES: UseStorage<2> = UseStorage::new();
    static mut CELL: MaybeUninit<CellStorage> = MaybeUninit::uninit();
    let before = tree.allowance.balance().unwrap();
    let mut peer_tree = Tree {
        first_slot: CAPACITY,
        allowance: tree.allowance,
        handle: tree.handle,
        nodes: [None; CAPACITY],
        count: 0,
    };
    let root = prepare_working_tree(&mut peer_tree, boot, range, None, &WITNESS);
    let native = root.store.material(root.id).unwrap().1.start();
    let root_supply = unsafe { QualifiedRoot::prepare(root.store, root.id, Fast) }.unwrap();
    let (mut custody, admin, _) = owner
        .create_projectable_context(
            root_supply,
            DeckPublication::new(RootSupply::new(context_supply, &ADMIN), &CLOSE),
            Fast,
        )
        .ok()
        .unwrap();
    let nest = owner.nest();
    let id = custody.context();
    custody.offer(smp::peer(), &PEER_SOURCE).unwrap();
    smp::start_context(nest, id, boot.device_tree().unwrap(), native);
    assert_eq!(custody.observe_use(), Ok(Some(Use::Installed(smp::peer()))));

    let physical = extent(range.end().get() - PAGE, range.end().get());
    let slot = unsafe {
        (&mut *(&raw mut CELL)).write(CellStorage::for_ordinary(&mut *(&raw mut ACCESSES)).unwrap())
    };
    let (home, object, cell, allocation) = shared::publish_cell(tree, slot, physical);
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(PAGE)).unwrap();
    let qualification = owner.qualification().id();
    let primary_request =
        cell::UseRequest::for_admitted(owner.context(), qualification, Rights::READ_WRITE);
    let peer_request = cell::UseRequest::for_admitted(id, qualification, Rights::READ);
    let (primary, _) = object
        .issue_access(
            RootSupply::new(supply, &FIRST),
            bytes,
            primary_request,
            Fast,
        )
        .unwrap();
    let (peer, _) = object
        .issue_access(RootSupply::new(supply, &SECOND), bytes, peer_request, Fast)
        .unwrap();
    let input = PRIMARY
        .prepare(primary, bytes, primary_request, Fast)
        .unwrap();
    let inline = unsafe {
        owner.map(
            Placement::Standalone,
            InternalAddress::new(ADDRESS),
            &PRIMARY,
            input,
            Fast,
        )
    }
    .unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ViewProgress::Active)
    );
    unsafe { (ADDRESS as *mut u64).write_volatile(VALUE) };
    let request = nest
        .prepare_project(inline.mapping(), id, admin, Rights::READ)
        .unwrap();
    let input = PEER.prepare(peer, bytes, peer_request, Fast).unwrap();
    let view = projections::project_from(request, input, &PEER).unwrap();
    projections::advance(view, ViewProgress::Active);
    let original = nest.observe_view(view).unwrap();
    let charged = tree.allowance.balance().unwrap();
    smp::probe_view_withdrawal(id, admin, native);
    assert_eq!(custody.observe_use(), Ok(Some(Use::Installed(smp::peer()))));
    assert_eq!(
        nest.inspect_deck(admin, Fast).unwrap().phase,
        nest::Phase::Living
    );
    assert_eq!(nest.observe_view(view), Ok(original));
    assert_eq!(original.phase, nest::ViewPhase::Active);
    assert_eq!(nest.deck_view(id), Ok(Some(view)));
    assert_eq!(nest.deck_member_at(id, 0), Ok(None));
    assert_eq!(tree.allowance.balance(), Ok(charged));

    nest.unproject(view, original.revision).unwrap();
    projections::advance(view, ViewProgress::Removed);
    peer.release().unwrap();
    cell_access::root(supply, &object, peer.pend_id())
        .reclaim(Fast)
        .unwrap();
    nest.unproject(inline, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(inline, Fast) },
        Ok(ViewProgress::Removed)
    );
    refund(home, object, primary, cell, allocation, physical, supply);

    smp::release_claimed(id, native);
    smp::withdraw_context(id);
    custody.collect_returned().unwrap();
    assert_eq!(custody.observe_deck(id).unwrap().root, Some(root.id));
    nest.close_deck_authorized(admin, Fast).unwrap();
    assert!(
        (0..(CAPACITY * 8 + 4)).any(|_| custody.advance_retirement().unwrap() == Progress::Retired)
    );
    assert_eq!(nest.observe_deck(id), Err(nest::Error::Gone));
    admin.release().unwrap();
    context_authority::settle(nest, owner.id(), context_supply);
    assert_eq!(tree.allowance.balance(), Ok(before));
    for node in peer_tree.nodes.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    limen_server::metal::platform::boot::treaty::write(
        "PASS view-withdrawal busy=1 same-link=1 same-leaf=1 two-room-slots=1 room-reuse=1 after-unmap=1 original-refund=1\n",
    );
}

#[inline(never)]
fn refund(
    home: CageOwner,
    object: Published<CellObject>,
    primary: HoldingAccess<CellPermit>,
    cell: CellId,
    allocation: AllocationId,
    physical: PhysicalRange,
    supply: &'static PendPool<CellPermit>,
) {
    primary.release().unwrap();
    cell_access::root(supply, &object, primary.pend_id())
        .reclaim(Fast)
        .unwrap();
    object.revoke(Fast).unwrap();
    assert!((0..16).any(|_| object.advance(Fast).unwrap() == ObjectProgress::Detached));
    let returned = shared::CELL_OBJECT.returned().unwrap().unwrap();
    let custody = returned.take().unwrap();
    assert_eq!(custody.id(), cell);
    custody.release(Fast).ok().unwrap();
    returned.retire(Fast).unwrap();
    let mut material = None;
    unsafe { shared::RETURN.retire(cell, &mut material, Fast) }.unwrap();
    let mut receipt = None;
    unsafe { material.unwrap().begin_return(&mut receipt) }
        .ok()
        .unwrap();
    let receipt = receipt.unwrap();
    let completed = receipt.finish(Fast).unwrap();
    assert_eq!(completed.allocation, allocation);
    assert_eq!(completed.physical, physical);
    receipt.acknowledge().unwrap();
    home.begin_close().unwrap();
    assert!((0..16).any(|_| home.advance_close(Fast).unwrap() == CloseProgress::Retired));
}
