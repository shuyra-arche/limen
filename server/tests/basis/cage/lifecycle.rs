use super::{Error, Generation, Lifecycle};

#[test]
fn private_and_closing_generations_keep_their_original_history() {
    let mut state = Lifecycle::Vacant(None);
    let first = state.next().unwrap();
    state = Lifecycle::Preparing(first);
    assert_eq!(state.live(), None);
    state.cancel(first);
    let second = state.next().unwrap();
    assert_ne!(second, first);
    state = Lifecycle::Preparing(second);
    state.publish(second);
    assert_eq!(state.live(), Some(second));
    state.shut();
    state.advance();
    state.shut();
    assert_eq!(state.cursor(), Ok(1));
    assert_eq!(state.check_open(), Err(Error::Shutting));
    state.retire();
    assert_eq!(state.instance(), None);
    assert_ne!(state.next().unwrap(), second);
    assert_eq!(
        Lifecycle::Vacant(Some(Generation::LAST)).next(),
        Err(Error::IdentityExhausted)
    );
}
