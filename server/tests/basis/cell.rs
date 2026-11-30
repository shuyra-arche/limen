use super::*;

static FIRST: AccessPreparation = AccessPreparation::new();
static SECOND: AccessPreparation = AccessPreparation::new();
static SOURCE: CellConstruction = CellConstruction::new();
static OTHER_SOURCE: CellConstruction = CellConstruction::new();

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
