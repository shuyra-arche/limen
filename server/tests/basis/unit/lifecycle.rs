use super::*;

#[test]
fn terminal_decision_keeps_binding_and_material_in_place_until_finish() {
    let mut unit = Unit {
        origin: Origin::default(),
        custody: Custody::Pool,
        execution: Execution::Pending((19u64, [17u8; 64], None)),
    };
    let end = End::Returned { value: 41 };
    assert_eq!(unit.lifecycle(), Lifecycle::Living);
    assert_eq!(unit.finish_end(), Err(Error::NotEnding));
    let (binding, material) = unit.living().unwrap();
    let addresses = (core::ptr::from_ref(binding), core::ptr::from_ref(material));
    assert_eq!(unit.begin_end(end), Ok(()));
    assert_eq!(unit.begin_end(end), Ok(()));
    assert_eq!(unit.begin_end(End::Cancelled), Err(Error::NotLive));
    let Execution::Pending((binding, material, Some(first))) = &unit.execution else {
        panic!()
    };
    assert_eq!(*first, end);
    assert_eq!(
        addresses,
        (core::ptr::from_ref(binding), core::ptr::from_ref(material))
    );
    assert_eq!(unit.lifecycle(), Lifecycle::Ending);
    assert_eq!(unit.living().unwrap_err(), Error::NotLive);
    assert_eq!(unit.delegate(), Err(Error::NotLive));
    assert_eq!(*unit.ending_binding().unwrap(), 19);
    assert_eq!(unit.finish_end(), Ok(Some((19, [17; 64]))));
    assert_eq!(unit.lifecycle(), Lifecycle::Ended(end));
    assert_eq!(unit.living().unwrap_err(), Error::NotLive);
    assert_eq!(unit.ending_binding().unwrap_err(), Error::NotEnding);
    assert_eq!(unit.finish_end(), Ok(None));
    assert_eq!(unit.begin_end(end), Ok(()));
    assert_eq!(unit.begin_end(End::Cancelled), Err(Error::NotLive));
}

#[test]
fn unpublished_records_never_expose_a_unit() {
    let storage = std::boxed::Box::leak(std::boxed::Box::new([Record::<u8, u8>::EMPTY]));
    let mut units = PoolState::initialize((), storage);
    assert!(matches!(
        units.unit(units.vacant().unwrap()),
        Err(Error::Gone)
    ));
    units.records.next_wide_issue(0, NonZeroU64::MAX);
    let reservation = units.reserve_with(|_| Ok(9)).unwrap();
    let original = reservation.id();
    assert!(matches!(units.unit(original), Err(Error::Gone)));
    units.cancel_with(reservation, |_, material| assert_eq!(material, 9));
    assert_eq!(units.vacant(), Err(Error::IdentityExhausted));
    assert!(matches!(units.unit(original), Err(Error::Gone)));
}
