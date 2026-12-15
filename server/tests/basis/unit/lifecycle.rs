use super::*;

#[test]
fn terminal_decision_keeps_binding_and_material_in_place_until_finish() {
    let mut unit = Unit {
        origin: Origin::default(),
        custody: Custody::Pool,
        execution: Execution::Held {
            binding: 19u64,
            material: [17u8; 64],
            phase: Phase::Living,
        },
    };
    let end = End::Returned { value: 41 };
    assert_eq!(unit.lifecycle(), Lifecycle::Living);
    assert_eq!(unit.finish_end(), Err(Error::NotEnding));
    let (binding, material) = unit.living().unwrap();
    let addresses = (core::ptr::from_ref(binding), core::ptr::from_ref(material));
    assert_eq!(unit.begin_end(end), Ok(()));
    assert_eq!(unit.begin_end(end), Ok(()));
    assert_eq!(unit.begin_end(End::Cancelled), Err(Error::NotLive));
    let Execution::Held {
        binding,
        material,
        phase: Phase::Ending(first),
    } = &unit.execution
    else {
        panic!()
    };
    assert_eq!(*first, end);
    assert_eq!(
        addresses,
        (core::ptr::from_ref(binding), core::ptr::from_ref(material))
    );
    assert_eq!(unit.lifecycle(), Lifecycle::Ending);
    assert_eq!(unit.finish_end(), Ok(Some((19, [17; 64]))));
    assert_eq!(unit.lifecycle(), Lifecycle::Ended(end));
    assert_eq!(unit.finish_end(), Ok(None));
    assert_eq!(unit.begin_end(end), Ok(()));
    assert_eq!(unit.begin_end(End::Cancelled), Err(Error::NotLive));
}

#[test]
fn unpublished_records_never_expose_a_unit() {
    let mut record = Record::<u8, u8>::EMPTY;
    for state in [
        RecordState::Vacant(Slot::new(0)),
        RecordState::Reserved,
        RecordState::Retired,
    ] {
        record.state = state;
        assert!(matches!(record.unit(), Err(Error::Gone)));
    }
}
