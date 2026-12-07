use super::*;

#[test]
fn terminal_decision_retains_original_material_until_finish() {
    let mut state = State::Living(17u8);
    let end = End::Returned { value: 41 };
    assert_eq!(state.lifecycle(), Ok(Lifecycle::Living));
    assert_eq!(state.finish_end(), Err(Error::NotEnding));
    assert_eq!(state.begin_end(end), Ok(()));
    assert_eq!(state.begin_end(end), Ok(()));
    assert_eq!(state.begin_end(End::Cancelled), Err(Error::NotLive));
    assert!(matches!(state, State::Ending { end: accepted, execution: 17 } if accepted == end));
    assert_eq!(state.lifecycle(), Ok(Lifecycle::Ending));
    assert_eq!(state.finish_end(), Ok(Some(17)));
    assert_eq!(state.lifecycle(), Ok(Lifecycle::Ended(end)));
    assert_eq!(state.finish_end(), Ok(None));
    assert_eq!(state.begin_end(end), Ok(()));
    assert_eq!(state.begin_end(End::Cancelled), Err(Error::NotLive));
}

#[test]
fn unpublished_records_cannot_accept_or_finish_an_end() {
    let slot = Slot::new(0).unwrap();
    let mut vacant = State::<u8>::Vacant(Some(slot));
    assert!(matches!(vacant, State::Vacant(Some(original)) if original == slot));
    assert_eq!(vacant.lifecycle(), Err(Error::Gone));
    assert_eq!(vacant.begin_end(End::Cancelled), Err(Error::NotLive));
    assert_eq!(vacant.finish_end(), Err(Error::NotEnding));
    for mut state in [State::<u8>::Reserved, State::Retired] {
        assert_eq!(state.lifecycle(), Err(Error::Gone));
        assert_eq!(state.begin_end(End::Cancelled), Err(Error::NotLive));
        assert_eq!(state.finish_end(), Err(Error::NotEnding));
    }
}
