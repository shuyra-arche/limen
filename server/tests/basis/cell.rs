use super::*;

static FIRST: AccessPreparation = AccessPreparation::new();
static SECOND: AccessPreparation = AccessPreparation::new();
static SOURCE: CellOrigin = CellOrigin::new();
static OTHER_SOURCE: CellOrigin = CellOrigin::new();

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
        source: &SOURCE,
    };
    let consumer = consumer();
    let rights = Rights::READ_WRITE;
    let (mut record, access) = AccessRecord::prepare(access_id(cell), range, rights, prepared);
    let wrong = ByteRange::new(ByteOffset::new(0), ByteOffset::new(2048)).unwrap();

    assert_eq!(record.check_consumer(&access, consumer), Err(Error::Access));
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, &SOURCE, wrong, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, &SOURCE, range, Rights::READ, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.accept_ordinary(&access, &SECOND, &SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(record.check_consumer(&access, consumer), Err(Error::Access));
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, &OTHER_SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, &SOURCE, range, rights, consumer),
        Ok(())
    );
    assert_eq!(record.check_consumer(&access, consumer), Ok(()));
    assert_eq!(
        record.accept_ordinary(&access, &FIRST, &SOURCE, range, rights, consumer),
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
        source: &SOURCE,
    };
    let consumer = consumer();
    let rights = Rights::READ_WRITE;
    let (mut old, original) = AccessRecord::prepare(access_id(first), range, rights, prepared);
    old.accept_ordinary(&original, &FIRST, &SOURCE, range, rights, consumer)
        .unwrap();

    let (mut record, current) = AccessRecord::prepare(access_id(next), range, rights, prepared);
    assert_ne!(current.id, original.id);
    assert_eq!(
        record.accept_ordinary(&original, &FIRST, &SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    assert_eq!(
        record.check_consumer(&current, consumer),
        Err(Error::Access)
    );
    record
        .accept_ordinary(&current, &FIRST, &SOURCE, range, rights, consumer)
        .unwrap();
    assert_eq!(
        record.check_consumer(&original, consumer),
        Err(Error::Scope)
    );
    assert_eq!(record.check_consumer(&current, consumer), Ok(()));
}

#[test]
fn exclusive_access_rejects_other_preparations_and_survives_failed_settlement() {
    let storage = std::boxed::Box::leak(std::boxed::Box::new(AccessStorage::<2>::new()));
    let mut store = OrdinaryAccesses::new(storage).unwrap();
    let cell = instance(Generation::FIRST);
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let rights = Rights::READ_WRITE;
    let consumer = consumer();
    let first = store.prepare(cell, range, rights, &FIRST, &SOURCE).unwrap();
    let second = store
        .prepare(cell, range, rights, &SECOND, &SOURCE)
        .unwrap();
    assert_eq!(store.retained(), 2);
    assert_eq!(
        store.accept_exclusive(&first, &FIRST, &SOURCE, range, rights, consumer),
        Err(Error::Occupied)
    );
    store.cancel(&second, &SECOND).unwrap();
    assert_eq!(store.retained(), 1);
    assert_eq!(
        store.accept_exclusive(&first, &SECOND, &SOURCE, range, rights, consumer),
        Err(Error::Scope)
    );
    store
        .accept_exclusive(&first, &FIRST, &SOURCE, range, rights, consumer)
        .unwrap();
    assert_eq!(store.retained(), 1);
    assert_eq!(store.cancel(&first, &FIRST), Err(Error::Scope));
    assert_eq!(store.cancel(&second, &SECOND), Err(Error::Scope));
    assert_eq!(store.settle(&second, consumer), Err(Error::Scope));
    let other = AccessConsumer(pend::UseTarget::new::<CellId>(
        2,
        Generation::FIRST,
        Slot::new(0).unwrap(),
        Generation::FIRST,
    ));
    assert_eq!(store.settle(&first, other), Err(Error::Scope));
    assert!(matches!(
        store.prepare(cell, range, rights, &SECOND, &SOURCE),
        Err(Error::Occupied)
    ));
    store.settle(&first, consumer).unwrap();
    assert_eq!(store.retained(), 0);
    let next = store.prepare(cell, range, rights, &FIRST, &SOURCE).unwrap();
    assert_ne!(first.id, next.id);
    assert_eq!(store.settle(&first, consumer), Err(Error::Scope));
    store.cancel(&next, &FIRST).unwrap();
    assert_eq!(store.retained(), 0);
}

#[test]
fn shared_access_and_preparation_retain_independent_obligations() {
    let storage = std::boxed::Box::leak(std::boxed::Box::new(AccessStorage::<2>::new()));
    let mut store = OrdinaryAccesses::new(storage).unwrap();
    let cell = instance(Generation::FIRST);
    let range = ByteRange::new(ByteOffset::new(0), ByteOffset::new(4096)).unwrap();
    let rights = Rights::READ_WRITE;
    let consumer = consumer();
    let first = store.prepare(cell, range, rights, &FIRST, &SOURCE).unwrap();
    let second = store
        .prepare(cell, range, rights, &SECOND, &SOURCE)
        .unwrap();
    store
        .accept_shared(&first, &FIRST, &SOURCE, range, rights, consumer)
        .unwrap();
    assert_eq!(store.retained(), 2);
    assert_eq!(
        store.accept_exclusive(&second, &SECOND, &SOURCE, range, rights, consumer),
        Err(Error::Occupied)
    );
    assert_eq!(store.settle(&second, consumer), Err(Error::Access));
    store.cancel(&second, &SECOND).unwrap();
    assert_eq!(store.retained(), 1);
    let third = store
        .prepare(cell, range, rights, &SECOND, &SOURCE)
        .unwrap();
    store
        .accept_shared(&third, &SECOND, &SOURCE, range, rights, consumer)
        .unwrap();
    store.settle(&first, consumer).unwrap();
    assert_eq!(store.retained(), 1);
    store.settle(&third, consumer).unwrap();
    assert_eq!(store.retained(), 0);
}
