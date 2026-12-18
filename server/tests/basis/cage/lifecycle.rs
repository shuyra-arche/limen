use super::{Error, Generation, State};

#[test]
fn private_and_closing_generations_keep_their_original_history() {
    let mut state = State::EMPTY;
    let first = state.prepare().unwrap();
    assert_eq!(state.prepare(), Err(Error::Installed));
    assert_eq!(state.publication.occupied_generation(), Some(first));
    assert_eq!(state.live(), None);
    state.cancel_prepared(first);
    let second = state.prepare().unwrap();
    assert_ne!(second, first);
    state.publish(second);
    assert_eq!(state.live(), Some(second));
    state.shut();
    state.advance();
    state.shut();
    assert_eq!(state.prepare(), Err(Error::Installed));
    assert_eq!(state.cursor(), Ok(1));
    assert_eq!(state.check_open(), Err(Error::Shutting));
    state.retire();
    assert_eq!(state.publication.occupied_generation(), None);
    let third = state.prepare().unwrap();
    assert_ne!(third, second);
    state.cancel_prepared(third);
    state.publication.generation = Some(Generation::LAST);
    assert_eq!(state.prepare(), Err(Error::IdentityExhausted));
    assert_eq!(state.live(), None);
    assert_eq!(state.publication.occupied_generation(), None);
}
