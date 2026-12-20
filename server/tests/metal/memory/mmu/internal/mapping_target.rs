//! Follow the address relation across a partial installation, removal and slot reuse.
use super::*;
use limen_server::basis::cell;
use limen_server::cross::custody::internal::Custody;

#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    span: mapping::SpanId,
    address: InternalAddress,
    cell: CellId,
    authority: HoldingAccess<CellPermit>,
    read_only: &impl Fn(u64, PhysicalAddress, u64),
    table: Table,
    cell_base: PhysicalAddress,
    second_word: u64,
) {
    const PAGE: u64 = 4096;
    let start = address.get();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(address)),
        Ok(None)
    );
    // Shared preparation requires a concrete consumer audience. The old
    // audience-free Origin preparation is no longer admitted.
    assert_eq!(
        FIRST_ACCESS.prepare(authority, bytes, Rights::READ.into(), Fast),
        Err(material::Error::Access)
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(None));
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(address)),
        Ok(None)
    );
    let access = FIRST_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ,
            ),
            Fast,
        )
        .unwrap();
    let id = unsafe { owner.map(span, address, &FIRST_ACCESS, access, Fast) }.unwrap();
    let relation = mapping::MemoObservation {
        id: id.memo(),
        placement: Some(span),
        range: limen_server::basis::nest::logical_range(address.range(bytes.length()).unwrap()),
        target: cell::Slice { cell, bytes },
    };
    assert_eq!(owner.nest().observe_memo(id.memo()), Ok(relation));
    for byte in [start, start + PAGE, start + 2 * PAGE - 1] {
        assert_eq!(
            owner
                .nest()
                .locate(owner.id())
                .memo_at(limen_server::basis::nest::logical_address(
                    InternalAddress::new(byte)
                )),
            Ok(Some(relation))
        );
    }
    for byte in [start - 1, start + 2 * PAGE] {
        assert_eq!(
            owner
                .nest()
                .locate(owner.id())
                .memo_at(limen_server::basis::nest::logical_address(
                    InternalAddress::new(byte)
                )),
            Ok(None)
        );
    }
    assert_eq!(
        unsafe { owner.advance_view(id, Fast) },
        Ok(ViewProgress::Pending)
    );
    owner.nest().unproject(id, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(id, Fast) },
        Ok(ViewProgress::Pending)
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(address)),
        Ok(Some(relation))
    );
    assert_eq!(
        unsafe { owner.advance_view(id, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(address)),
        Ok(None)
    );

    // Reuse the starting address for just the original second Cell page.
    let bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let access = FIRST_ACCESS
        .prepare(
            authority,
            bytes,
            material::grip::Spec::for_admitted(
                owner.deck(),
                owner.qualification().id(),
                Rights::READ,
            ),
            Fast,
        )
        .unwrap();
    let replacement = unsafe { owner.map(span, address, &FIRST_ACCESS, access, Fast) }.unwrap();
    assert_ne!(replacement, id);
    assert_eq!(
        owner.nest().observe_memo(id.memo()),
        Err(mapping::Error::Gone)
    );
    let observed = owner
        .nest()
        .locate(owner.id())
        .memo_at(limen_server::basis::nest::logical_address(address))
        .unwrap()
        .unwrap();
    assert_eq!(observed.id, replacement.memo());
    assert_eq!(observed.placement, Some(span));
    assert_eq!(observed.target, cell::Slice { cell, bytes });
    assert_eq!(
        observed.range,
        limen_server::basis::nest::logical_range(address.range(bytes.length()).unwrap())
    );
    assert_eq!(
        unsafe { owner.advance_view(replacement, Fast) },
        Ok(ViewProgress::Active)
    );
    let original_page = cell_base.advance(ByteLength::new(PAGE)).unwrap();
    read_only(start, original_page, unsafe { descriptor(table, start) });
    // The fixture owns the installed, naturally aligned RAM mapping and keeps
    // the accepted Cell alive until after this load and native withdrawal.
    assert_eq!(
        unsafe { (start as *const u64).read_volatile() },
        second_word
    );
    owner.nest().begin_unmap(replacement.memo()).unwrap();
    assert_eq!(
        unsafe { owner.advance_view(replacement, Fast) },
        Ok(ViewProgress::Removed)
    );
    assert_eq!(
        owner
            .nest()
            .locate(owner.id())
            .memo_at(limen_server::basis::nest::logical_address(address)),
        Ok(None)
    );
    metal::boot::treaty::write(
        "PASS mapping-target original-cell=1 nonzero-offset=1 half-open=1 partial-retirement=1 stale=1 release=1\n",
    );
}
