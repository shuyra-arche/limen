use super::*;
use std::boxed::Box;

static FIRST: AccessPreparation = AccessPreparation::new();
static SECOND: AccessPreparation = AccessPreparation::new();
static ORIGIN: CellOrigin = CellOrigin::new();
static OTHER_ORIGIN: CellOrigin = CellOrigin::new();
const SOURCE: PreparationSource = PreparationSource::Origin(&ORIGIN);
const OTHER_SOURCE: PreparationSource = PreparationSource::Origin(&OTHER_ORIGIN);

fn consumer() -> AccessConsumer {
    AccessConsumer(pend::UseTarget::new::<CellId>(
        1,
        Generation::FIRST,
        Slot::new(0).unwrap(),
        Generation::FIRST,
    ))
}

fn instance(generation: Generation) -> CellId {
    CellId {
        slot: 1,
        generation,
    }
}

fn access_id(cell: CellId) -> AccessId {
    AccessId(Key::new(cell, Slot::new(0).unwrap(), Generation::FIRST))
}

#[test]
fn prepared_access_is_not_an_accepted_access() {
    let cell = instance(Generation::FIRST);
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let prepared = AccessState::Prepared {
        receiver: &FIRST,
        source: SOURCE,
    };
    let consumer = consumer();
    let rights = Rights::READ_WRITE;
    let (mut record, access) = AccessRecord::prepare(access_id(cell), range, rights, prepared);
    let wrong = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2048)).unwrap();

    assert_eq!(record.check_consumer(&access, consumer), Err(Error::Access));
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, SOURCE, wrong, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, SOURCE, range, Rights::READ, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.accept_ordinary(&access, &SECOND, SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(record.check_consumer(&access, consumer), Err(Error::Access));
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, OTHER_SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, SOURCE, range, rights, consumer),
        Ok(())
    );
    assert_eq!(record.check_consumer(&access, consumer), Ok(()));
    let other = AccessConsumer(pend::UseTarget::new::<CellId>(
        2,
        Generation::FIRST,
        Slot::new(0).unwrap(),
        Generation::FIRST,
    ));
    assert_eq!(record.check_consumer(&access, other), Err(Error::Scope));
    assert_eq!(record.check_consumer(&access, consumer), Ok(()));
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, SOURCE, range, rights, consumer),
        Err(Error::Access)
    );
}

#[test]
fn reusing_the_cell_position_does_not_reuse_the_access_identity() {
    let first = instance(Generation::FIRST);
    let next = instance(Generation::next(Some(first.generation)).unwrap());
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let prepared = AccessState::Prepared {
        receiver: &FIRST,
        source: SOURCE,
    };
    let consumer = consumer();
    let rights = Rights::READ_WRITE;
    let (mut old, original) = AccessRecord::prepare(access_id(first), range, rights, prepared);
    old.accept_ordinary(&original, &FIRST, SOURCE, range, rights, consumer)
        .unwrap();

    let (mut record, current) = AccessRecord::prepare(access_id(next), range, rights, prepared);
    assert_ne!(current.id, original.id);
    assert_eq!(
        record.accept_ordinary(&original, &FIRST, SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.check_consumer(&current, consumer),
        Err(Error::Access)
    );
    record
        .accept_ordinary(&current, &FIRST, SOURCE, range, rights, consumer)
        .unwrap();
    assert_eq!(
        record.check_consumer(&original, consumer),
        Err(Error::Scope)
    );
    assert_eq!(record.check_consumer(&current, consumer), Ok(()));
}

#[test]
fn exclusive_acceptance_owns_the_gate_until_the_original_access_settles() {
    let mut store = OrdinaryAccesses::new(Box::leak(Box::new(AccessStorage::<2>::new()))).unwrap();
    let cell = instance(Generation::FIRST);
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let rights = Rights::READ;
    let first = store.prepare(cell, range, rights, &FIRST, SOURCE).unwrap();
    let second = store
        .prepare(cell, range, rights, &SECOND, SOURCE)
        .unwrap();
    assert_eq!(
        store.accept(&first, &FIRST, SOURCE, range, rights, consumer(), true),
        Err(Error::Occupied)
    );
    store.cancel(&second, &SECOND).unwrap();
    assert_eq!(
        store.accept(&first, &SECOND, SOURCE, range, rights, consumer(), true),
        Err(Error::Scope)
    );
    let next = store
        .prepare(cell, range, rights, &SECOND, SOURCE)
        .unwrap();
    store.cancel(&next, &SECOND).unwrap();
    store
        .accept(&first, &FIRST, SOURCE, range, rights, consumer(), true)
        .unwrap();
    assert_eq!(store.cancel(&first, &FIRST), Err(Error::Scope));
    assert_eq!(store.cancel(&second, &SECOND), Err(Error::Scope));
    assert!(matches!(
        store.prepare(cell, range, rights, &SECOND, SOURCE),
        Err(Error::Occupied)
    ));
    store.settle(first.id);
    assert!(store.is_empty());
    let next = store
        .prepare(cell, range, rights, &SECOND, SOURCE)
        .unwrap();
    assert_ne!(first.id, next.id);
    assert!(matches!(store.cancel(&first, &FIRST), Err(Error::Scope)));
    store
        .accept(&next, &SECOND, SOURCE, range, rights, consumer(), false)
        .unwrap();
    let another = store.prepare(cell, range, rights, &FIRST, SOURCE).unwrap();
    store.cancel(&another, &FIRST).unwrap();
    store.settle(next.id);
    assert!(store.is_empty());
}

#[test]
fn wrong_slot_kind_rejects_publication_without_consuming_identity() {
    let ordinary = Box::leak(Box::new(
        CellSlot::for_ordinary(Box::leak(Box::new(AccessStorage::<1>::new()))).unwrap(),
    ));
    let table = Box::leak(Box::new(CellSlot::for_table()));
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    ordinary.plan(&mut plan);
    table.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert!(matches!(ordinary.preflight_table(held), Err(Error::Scope)));
        assert!(matches!(table.preflight_ordinary(held), Err(Error::Scope)));
        let ordinary_id = ordinary.preflight_ordinary(held).unwrap().id;
        let table_id = table.preflight_table(held).unwrap();
        assert_ne!(ordinary_id, table_id);
        assert_eq!(ordinary_id.generation, Generation::FIRST);
        assert_eq!(table_id.generation, Generation::FIRST);
        assert_eq!(ordinary.preflight_ordinary(held).unwrap().id, ordinary_id);
        assert_eq!(table.preflight_table(held).unwrap(), table_id);
    })
    .unwrap();
}

#[test]
fn prepaid_return_is_not_an_empty_or_received_position() {
    let returning = CellReturn::new();
    let id = instance(Generation::FIRST);
    let other = instance(Generation::next(Some(id.generation)).unwrap());
    let mut workspace = TurnWorkspace::<1>::new();
    let mut plan = workspace.plan();
    returning.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert_eq!(returning.check_empty(held), Ok(()));
        assert_eq!(returning.reserve(held, id), Ok(()));
        assert_eq!(returning.observe_locked(held), None);
        assert_eq!(returning.check_empty(held), Err(Error::Occupied));
        assert_eq!(returning.reserve(held, other), Err(Error::Occupied));
        assert_eq!(returning.check_reserved(held, id), Ok(()));
        assert_eq!(returning.cancel_reserved(held, other), Err(Error::Scope));
    })
    .unwrap();
    assert_eq!(returning.observe(), Ok(None));
    assert_eq!(returning.reservation(), Ok(Some(id)));
    let mut plan = workspace.plan();
    returning.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        assert_eq!(returning.cancel_reserved(held, id), Ok(()));
        assert_eq!(returning.check_empty(held), Ok(()));
        assert_eq!(returning.reserve(held, other), Ok(()));
        assert_eq!(returning.check_reserved(held, id), Err(Error::Scope));
        assert_eq!(returning.cancel_reserved(held, other), Ok(()));
    })
    .unwrap();
    assert_eq!(returning.reservation(), Ok(None));
}

#[test]
fn original_disposition_return_cannot_be_replaced_by_a_vacant_receiver() {
    let original: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let other: &'static CellReturn = Box::leak(Box::new(CellReturn::new()));
    let id = instance(Generation::FIRST);
    let stale = instance(Generation::next(Some(id.generation)).unwrap());
    let mut workspace = TurnWorkspace::<2>::new();
    let mut plan = workspace.plan();
    original.plan(&mut plan);
    other.plan(&mut plan);
    plan.acquire(TurnMode::Fast, |held| {
        original.reserve(held, id).unwrap();
        assert_eq!(original.check_disposition(held, id, Some(original)), Ok(()));
        assert_eq!(
            other.check_disposition(held, id, Some(original)),
            Err(Error::Scope)
        );
        assert_eq!(
            original.check_disposition(held, stale, Some(original)),
            Err(Error::Scope)
        );
        assert_eq!(
            original.check_disposition(held, id, None),
            Err(Error::Occupied)
        );
        assert_eq!(other.check_disposition(held, id, None), Ok(()));
        assert_eq!(original.cancel_reserved(held, id), Ok(()));
    })
    .unwrap();
}
