//! Follow the address relation across a partial installation, removal and slot reuse.
use super::*;
use limen_server::cross::mapping::internal::Custody;

#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut Custody<'_, '_>,
    span: nest::SpanId,
    address: InternalAddress,
    cell: CellId,
    read_only: &impl Fn(u64, PhysicalAddress, u64),
    table: Table,
    cell_base: PhysicalAddress,
    second_word: u64,
) {
    const PAGE: u64 = 4096;
    let start = address.get();
    let bytes = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2 * PAGE)).unwrap();
    assert_eq!(
        owner.nest().mapping_at(owner.id(), address.into()),
        Ok(None)
    );
    let unscoped = DATA_CONSTRUCTION
        .prepare(cell, bytes, Rights::READ, &FIRST_ACCESS, Fast)
        .unwrap();
    assert_eq!(
        unsafe { owner.map(span, address, &FIRST_ACCESS, unscoped, Fast) },
        Err(nest::Error::Cell(cell::Error::Scope))
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(unscoped)));
    assert_eq!(
        owner.nest().mapping_at(owner.id(), address.into()),
        Ok(None)
    );
    FIRST_ACCESS.cancel(unscoped, Fast).unwrap();
    let access = DATA_CONSTRUCTION
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ,
            ),
            &FIRST_ACCESS,
            Fast,
        )
        .unwrap();
    let id = unsafe { owner.map(span, address, &FIRST_ACCESS, access, Fast) }.unwrap();
    let relation = nest::MappingObservation {
        id: id.mapping(),
        placement: nest::Placement::Reserved(span),
        range: address.range(bytes.length()).unwrap().into(),
        target: cell::CellRegion { cell, bytes },
    };
    assert_eq!(owner.nest().observe_mapping(id.mapping()), Ok(relation));
    for byte in [start, start + PAGE, start + 2 * PAGE - 1] {
        assert_eq!(
            owner
                .nest()
                .mapping_at(owner.id(), InternalAddress::new(byte).into()),
            Ok(Some(relation))
        );
    }
    for byte in [start - 1, start + 2 * PAGE] {
        assert_eq!(
            owner
                .nest()
                .mapping_at(owner.id(), InternalAddress::new(byte).into()),
            Ok(None)
        );
    }
    assert_eq!(
        unsafe { owner.advance_projection(id, Fast) },
        Ok(ProjectionProgress::Pending)
    );
    owner.nest().unproject(id, 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(id, Fast) },
        Ok(ProjectionProgress::Pending)
    );
    assert_eq!(
        owner.nest().mapping_at(owner.id(), address.into()),
        Ok(Some(relation))
    );
    assert_eq!(
        unsafe { owner.advance_projection(id, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(
        owner.nest().mapping_at(owner.id(), address.into()),
        Ok(None)
    );

    // Reuse the starting address for just the original second Cell page.
    let bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let access = DATA_CONSTRUCTION
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_admitted(
                owner.context(),
                owner.qualification().id(),
                Rights::READ,
            ),
            &FIRST_ACCESS,
            Fast,
        )
        .unwrap();
    let replacement = unsafe { owner.map(span, address, &FIRST_ACCESS, access, Fast) }.unwrap();
    assert_ne!(replacement, id);
    assert_eq!(
        owner.nest().observe_mapping(id.mapping()),
        Err(nest::Error::Gone)
    );
    let observed = owner
        .nest()
        .mapping_at(owner.id(), address.into())
        .unwrap()
        .unwrap();
    assert_eq!(observed.id, replacement.mapping());
    assert_eq!(observed.target, cell::CellRegion { cell, bytes });
    assert_eq!(
        observed.range,
        address.range(bytes.length()).unwrap().into()
    );
    assert_eq!(
        unsafe { owner.advance_projection(replacement, Fast) },
        Ok(ProjectionProgress::Active)
    );
    let original_page = cell_base.advance(ByteLength::new(PAGE)).unwrap();
    read_only(start, original_page, unsafe { descriptor(table, start) });
    // The fixture owns the installed, naturally aligned RAM mapping and keeps
    // the accepted Cell alive until after this load and native withdrawal.
    assert_eq!(
        unsafe { (start as *const u64).read_volatile() },
        second_word
    );
    owner.nest().begin_unmap(replacement.mapping()).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(replacement, Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(
        owner.nest().mapping_at(owner.id(), address.into()),
        Ok(None)
    );
    limen_server::metal::platform::boot::treaty::write(
        "PASS mapping-target original-cell=1 nonzero-offset=1 half-open=1 partial-retirement=1 stale=1 release=1\n",
    );
}
