//! Follow the address relation across a partial installation, removal and slot reuse.
use super::*;

#[inline(never)]
pub(super) unsafe fn check(
    owner: &mut LocalNest<'_, '_>,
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
    assert_eq!(owner.mapping_at(address), Ok(None));
    let unscoped = DATA_CONSTRUCTION
        .prepare(cell, bytes, Rights::READ, &FIRST_ACCESS, Fast)
        .unwrap();
    assert_eq!(
        unsafe { owner.map(span, address, &FIRST_ACCESS, unscoped, Fast) },
        Err(nest::Error::Cell(cell::Error::Scope))
    );
    assert_eq!(FIRST_ACCESS.observe(), Ok(Some(unscoped)));
    assert_eq!(owner.mapping_at(address), Ok(None));
    FIRST_ACCESS.cancel(unscoped, Fast).unwrap();
    let access = DATA_CONSTRUCTION
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(owner.context(), Rights::READ),
            &FIRST_ACCESS,
            Fast,
        )
        .unwrap();
    let id = unsafe { owner.map(span, address, &FIRST_ACCESS, access, Fast) }.unwrap();
    let relation = nest::MappingObservation {
        id,
        placement: nest::Placement::Reserved(span),
        range: address.range(bytes.length()).unwrap(),
        target: cell::CellRegion { cell, bytes },
    };
    assert_eq!(owner.observe_mapping(id), Ok(relation));
    for byte in [start, start + PAGE, start + 2 * PAGE - 1] {
        assert_eq!(
            owner.mapping_at(InternalAddress::new(byte)),
            Ok(Some(relation))
        );
    }
    for byte in [start - 1, start + 2 * PAGE] {
        assert_eq!(owner.mapping_at(InternalAddress::new(byte)), Ok(None));
    }
    assert_eq!(
        unsafe { owner.advance_projection(id.projection(), Fast) },
        Ok(ProjectionProgress::Pending)
    );
    owner.unproject(id.projection(), 1).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(id.projection(), Fast) },
        Ok(ProjectionProgress::Pending)
    );
    assert_eq!(owner.mapping_at(address), Ok(Some(relation)));
    assert_eq!(
        unsafe { owner.advance_projection(id.projection(), Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(owner.mapping_at(address), Ok(None));

    // Reuse the starting address for just the original second Cell page.
    let bytes = ByteRange::new(ByteOffset::new(PAGE), ByteOffset::new(2 * PAGE)).unwrap();
    let access = DATA_CONSTRUCTION
        .prepare(
            cell,
            bytes,
            cell::AccessRequest::for_context(owner.context(), Rights::READ),
            &FIRST_ACCESS,
            Fast,
        )
        .unwrap();
    let replacement = unsafe { owner.map(span, address, &FIRST_ACCESS, access, Fast) }.unwrap();
    assert_ne!(replacement, id);
    assert_eq!(owner.observe_mapping(id), Err(nest::Error::Gone));
    let observed = owner.mapping_at(address).unwrap().unwrap();
    assert_eq!(observed.id, replacement);
    assert_eq!(observed.target, cell::CellRegion { cell, bytes });
    assert_eq!(observed.range, address.range(bytes.length()).unwrap());
    assert_eq!(
        unsafe { owner.advance_projection(replacement.projection(), Fast) },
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
    owner.begin_unmap(replacement).unwrap();
    assert_eq!(
        unsafe { owner.advance_projection(replacement.projection(), Fast) },
        Ok(ProjectionProgress::Removed)
    );
    assert_eq!(owner.mapping_at(address), Ok(None));
    limen_server::metal::platform::boot::treaty::write(
        "PASS mapping-target original-cell=1 nonzero-offset=1 half-open=1 partial-retirement=1 stale=1 release=1\n",
    );
}
