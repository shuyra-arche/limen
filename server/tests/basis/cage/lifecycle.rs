use super::{Error, Generation, Lifecycle};

#[test]
fn private_and_closing_generations_keep_their_original_history() {
    let mut state = Lifecycle::Vacant(None);
    let first = state.prepare().unwrap();
    assert_eq!(state.prepare(), Err(Error::Installed));
    assert_eq!(state.instance(), Some(first));
    assert_eq!(state.live(), None);
    state.cancel(first);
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
    assert_eq!(state.instance(), None);
    assert_ne!(state.prepare().unwrap(), second);
    assert_eq!(
        Lifecycle::Vacant(Some(Generation::LAST)).prepare(),
        Err(Error::IdentityExhausted)
    );
}
