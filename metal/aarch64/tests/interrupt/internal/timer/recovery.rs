use super::{Failure, Pending, Reception, State, TimerEffect};
use crate::interrupt::gic::reception::Mode;

#[test]
fn confirmation_resumes_the_original_owner_after_each_split_effect() {
    let mut timer = State::Armed(42);
    let mut receiver = Reception::Empty;
    receiver.begin_read().unwrap();
    receiver.finish_read(27).unwrap();
    assert_eq!(Pending::resolve(timer, receiver), Err(Failure::Busy));
    timer.begin_stop(42).unwrap();
    assert!(timer.finish_stop(false).is_err());
    assert_eq!(
        Pending::resolve(timer, receiver),
        Ok(Some(Pending::Comparator(TimerEffect::Clearing)))
    );
    timer.finish_stop(true).unwrap();
    assert_eq!(timer.effect(), None);
    let pending = Pending::resolve(timer, receiver).unwrap().unwrap();
    assert_eq!(pending, Pending::Receiver);
    assert_eq!(pending.effect(), TimerEffect::Clearing);
    receiver.begin_priority_drop(27).unwrap();
    assert_eq!(receiver.claim(), None);
    assert_eq!(
        Pending::resolve(timer, receiver),
        Ok(Some(Pending::Receiver))
    );
    receiver.finish_priority_drop(27, Mode::Split).unwrap();
    assert_eq!(
        Pending::resolve(timer, receiver),
        Ok(Some(Pending::Receiver))
    );
    assert_eq!(receiver.begin_priority_drop(27), Err(Failure::Busy));
    receiver.begin_deactivation(27).unwrap();
    assert_eq!(
        Pending::resolve(timer, receiver),
        Ok(Some(Pending::Receiver))
    );
    receiver.finish_deactivation(27).unwrap();
    assert_eq!(Pending::resolve(timer, receiver), Ok(None));
}

#[test]
fn replacement_preserves_both_counts_and_cannot_clear_an_unrelated_claim() {
    let mut state = State::Armed(60);
    state.begin_program(Some(60), 10, 40).unwrap();
    let effect = TimerEffect::Programming {
        previous: Some(60),
        requested: 40,
    };
    assert_eq!(
        Pending::resolve(state, Reception::Empty),
        Ok(Some(Pending::Comparator(effect)))
    );
    assert_eq!(
        Pending::resolve(state, Reception::Claimed(28)),
        Err(Failure::Busy)
    );
    assert_eq!(state.effect(), Some(effect));
}
