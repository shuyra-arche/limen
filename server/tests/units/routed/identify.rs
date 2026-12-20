use super::{
    Fast, PAGE, PendPool, ROUTE_CASES, RouteGrant, identify_entry, pager_image, route_words, write,
};

#[inline(never)]
pub(in super::super) fn check_route(
    execution: &'static guest::execution::Resident,
    binding: limen_server::cross::custody::internal::Binding,
    permit: limen_server::basis::pend::HoldingAccess<limen_server::basis::mapping::DeckPermit>,
    records: &'static PendPool<RouteGrant>,
) {
    use {
        limen_server::{
            basis::{
                cage::{self, CageStorage, CloseProgress, ObjectProgress},
                pend::{RecordCursor, RecordDiscovery},
                unit::End,
            },
            cross::{
                admission,
                continuation::ending,
                founding::create_user_local,
                holding::CageSource,
                occupancy::{entry, leave},
            },
            units::{
                execution::ExecutionProvider,
                request::{self, ReceiptRights, RouteSlot, RouteTarget},
            },
        },
        metal::processor::treaty::user::Image,
    };

    static ISSUER: CageStorage = CageStorage::new();
    static TARGET: CageStorage = CageStorage::new();
    static FULL: RouteSlot = RouteSlot::new();
    static STATUS: RouteSlot = RouteSlot::new();
    let issuer = ISSUER.create().unwrap();
    let target = TARGET.create().unwrap();
    let provider = ExecutionProvider::new(&execution.units).unwrap();
    let image = Image {
        entry: identify_entry(),
        arguments: ROUTE_CASES as usize,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    let create = || unsafe {
        create_user_local(
            &execution.units,
            limen_server::entry::hook::user(image),
            binding,
            permit,
            target.reference(),
        )
        .unwrap()
    };
    let unit = create();
    let open = |slot, rights, receive| {
        provider.routes().open(
            &issuer,
            slot,
            records,
            RouteTarget {
                unit,
                cage: &target,
                receive,
                rights,
            },
            Fast,
        )
    };
    let install_pair = |slot, rights, receive| {
        let publication = open(slot, rights, receive).unwrap();
        let handles = target.receipts().initial_result(receive).unwrap().unwrap();
        let words = [
            target.expose_handle(handles.as_slice()[0]).unwrap().word(),
            target.expose_handle(handles.as_slice()[1]).unwrap().word(),
        ];
        target.receipts().forget(receive).unwrap();
        (publication, handles, words)
    };
    let initial = target.reserve_initial(2).unwrap();
    let (full, full_handles, [route, receipt]) = install_pair(&FULL, ReceiptRights::FULL, initial);

    // With only one free position the pair cannot be reserved. A one-slot
    // consent must not publish just the Route or consume its ordinal.
    let partial = target.reserve_initial(1).unwrap();
    assert_eq!(target.reserve_initial(2), Err(cage::Error::Capacity));
    assert!(matches!(
        open(&STATUS, ReceiptRights::STATUS, partial),
        Err(request::Error::Cage(cage::Error::TypeMismatch))
    ));
    let receipts = target.receipts();
    assert_eq!(receipts.initial_result(partial), Ok(None));
    assert_eq!(receipts.cancel(partial), Ok(cage::Cancel::Cancelled));
    receipts.forget(partial).unwrap();

    // A valid pair reservation survives a collision at the provider's slot.
    // Retry the exact reservation on a free slot, without skipping an ordinal.
    let pending = target.reserve_initial(2).unwrap();
    assert!(matches!(
        open(&FULL, ReceiptRights::STATUS, pending),
        Err(request::Error::Cage(cage::Error::Installed))
    ));
    assert_eq!(target.receipts().initial_result(pending), Ok(None));
    let (status, status_handles, [limited_route, limited_receipt]) =
        install_pair(&STATUS, ReceiptRights::STATUS, pending);
    let [low, high] = full.id().words();
    let [limited_low, limited_high] = status.id().words();
    assert_eq!([limited_low, limited_high], [low + 1, high]);
    let cases = |rows: &[[u64; 7]], yielding: bool| {
        // This fixed-local fixture updates its physical page only after
        // the previous occupancy actually left. User has a read-only leaf.
        let words = route_words();
        unsafe {
            words.write(ROUTE_CASES + 24);
            words.add(1).write(rows.len() as u64);
            words.add(2).write(u64::from(yielding));
            words
                .add(3)
                .cast::<[u64; 7]>()
                .copy_from_nonoverlapping(rows.as_ptr(), rows.len());
        }
    };
    let dispatch = |unit| {
        let occupied = entry::enter(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            execution.terminal,
        )
        .unwrap()
        .unwrap();
        assert_eq!(occupied.unit(), unit);
        leave::vacate(
            &execution.units,
            &execution.room,
            &execution.dispatchers,
            occupied,
        )
        .unwrap();
    };
    let finish = |unit| {
        ending::finish_end(&execution.units, &execution.room, unit).unwrap();
        assert_eq!(
            execution.units.reap(unit),
            Ok(End::Returned { value: 0x723 })
        );
    };
    let source = CageSource::from_owner(&target);
    cases(
        &[
            [receipt, route, 7, 0, 0, low, high],
            [receipt, route, 7, 1, 0, low, high],
            [receipt, route, 1, 1, 2, 0, 0],
            [
                limited_receipt,
                limited_route,
                1,
                0,
                0,
                limited_low,
                limited_high,
            ],
            [limited_receipt, limited_route, 3, 0, 3, 0, 0],
            [limited_receipt, limited_route, 5, 0, 3, 0, 0],
            [limited_receipt, limited_route, 7, 0, 3, 0, 0],
            [limited_receipt, route, 1, 0, 3, 0, 0],
            [receipt, limited_route, 1, 0, 3, 0, 0],
            [receipt, limited_route, 7, 1, 3, 0, 0],
            [route, route, 1, 0, 3, 0, 0],
            [route, receipt, 1, 0, 3, 0, 0],
            [receipt, route, 7, 0, 0, low, high],
        ],
        true,
    );
    admission::submit(&execution.units, &execution.room, unit).unwrap();
    dispatch(unit);
    full.shut(Fast).unwrap();
    status.receipt_revoker.revoke().unwrap();
    cases(
        &[
            [receipt, route, 7, 0, 0, low, high],
            [receipt, route, 7, 1, 3, 0, 0],
            [limited_receipt, limited_route, 1, 0, 3, 0, 0],
        ],
        false,
    );
    dispatch(unit);
    finish(unit);

    source.release(status_handles.as_slice()[1], Fast).unwrap();
    let replacement = create();
    assert_ne!(replacement, unit);
    cases(
        &[
            [receipt, route, 1, 0, 3, 0, 0],
            [limited_receipt, limited_route, 1, 0, 4, 0, 0],
        ],
        false,
    );
    admission::submit(&execution.units, &execution.room, replacement).unwrap();
    dispatch(replacement);
    finish(replacement);

    for handle in full_handles.as_slice() {
        source.release(*handle, Fast).unwrap();
    }
    source.release(status_handles.as_slice()[0], Fast).unwrap();
    for access in [full, status] {
        access.revoke(Fast).unwrap();
        assert!((0..16).any(|_| access.advance(Fast).unwrap() == ObjectProgress::Detached));
        let mut cursor = RecordCursor::default();
        let mut reclaimed = 0;
        for _ in 0..16 {
            match access.discover_root(records, &mut cursor, 64).unwrap() {
                RecordDiscovery::Found(root) => {
                    root.reclaim(Fast).unwrap();
                    reclaimed += 1;
                }
                RecordDiscovery::More => {}
                RecordDiscovery::End => break,
            }
        }
        assert_eq!(reclaimed, 2);
        access.retire(Fast).unwrap();
    }
    for cage in [&issuer, &target] {
        cage.begin_close().unwrap();
        assert!((0..16).any(|_| cage.advance_close(Fast).unwrap() == CloseProgress::Retired));
    }
    write(
        "PASS exact Provider pair, status-only, Shut, revoked, stale, and reused Unit Identify\n",
    );
}
