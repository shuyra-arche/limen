use super::{ClearStep, Clearing, Effect, Event, Failure, Prior, ProgramStep, Programming, State};

#[test]
fn retry_validates_the_native_target_before_settling_the_old_comparison() {
    let now = u64::MAX - 2;
    let clear = Clearing {
        prior: Prior::Armed(now),
        step: ClearStep::Compare,
    };
    for original in [
        State::Clearing(clear),
        State::AwaitingClear(clear.prior),
        State::Uncertain(Effect::Clearing(clear)),
    ] {
        assert_eq!(original.prepare_retry(now, u64::MAX), Err(Failure::Range));
        assert_eq!(original.prepare_retry(now, now), Err(Failure::Range));
        assert_eq!(
            original.prepare_retry(now, now + 1),
            Ok(State::Programming(Programming {
                previous: None,
                requested: now + 1,
                step: ProgramStep::Compare,
            }))
        );
    }
    assert_eq!(
        State::Armed(now).prepare_retry(now, now + 1),
        Err(Failure::Busy)
    );
}

#[test]
fn only_confirmed_deadlines_can_authorize_expiry() {
    let replacement = Programming {
        previous: Some(100),
        requested: 200,
        step: ProgramStep::Enable,
    };
    assert_eq!(State::Armed(100).deadline(), Some(100));
    for state in [
        State::Inherited(Some(100)),
        State::Programming(replacement),
        State::Uncertain(Effect::Programming(replacement)),
        State::AwaitingClear(Prior::Programming(replacement)),
    ] {
        assert_eq!(state.deadline(), None);
    }
    assert_eq!(State::Armed(200).deadline(), Some(200));
}

#[test]
fn clear_resumes_observation_after_unconfirmed_programming() {
    let mut state = State::Armed(100);
    let program = Programming {
        previous: Some(100),
        requested: 80,
        step: ProgramStep::Compare,
    };
    state
        .advance(Event::Rearm {
            now: 20,
            target: 80,
        })
        .unwrap();
    assert_eq!(state, State::Programming(program));
    assert_eq!(state.advance(Event::Enabled(true)), Err(Failure::Busy));
    assert_eq!(
        state.advance(Event::Compared(Err(Failure::Firmware(-1)))),
        Err(Failure::Firmware(-1))
    );
    assert_eq!(state, State::Uncertain(Effect::Programming(program)));
    assert!(state.deadline().is_none());
    assert_eq!(
        state.advance(Event::Arm {
            now: 21,
            target: 81
        }),
        Err(Failure::Busy)
    );

    let prior = Prior::Programming(program);
    let clearing = Clearing {
        prior,
        step: ClearStep::Mask,
    };
    state.advance(Event::Shut).unwrap();
    assert_eq!(state, State::Clearing(clearing));
    assert_eq!(
        state.advance(Event::Masked(false)),
        Err(Failure::Unconfirmed)
    );
    assert_eq!(state, State::Uncertain(Effect::Clearing(clearing)));
    assert_eq!(state.advance(Event::Shut), Err(Failure::Busy));
    state.advance(Event::Masked(true)).unwrap();
    assert_eq!(
        state.advance(Event::Compared(Err(Failure::Unconfirmed))),
        Err(Failure::Unconfirmed)
    );
    assert_eq!(
        state,
        State::Uncertain(Effect::Clearing(Clearing {
            prior,
            step: ClearStep::Compare,
        }))
    );
    assert_eq!(state.advance(Event::Shut), Err(Failure::Busy));
    assert_eq!(state.advance(Event::Masked(true)), Err(Failure::Busy));
    state.advance(Event::Compared(Ok(()))).unwrap();
    assert_eq!(state, State::AwaitingClear(prior));
    assert_eq!(state.advance(Event::Drained(false)), Err(Failure::Busy));
    state.advance(Event::Shut).unwrap();
    assert_eq!(state, State::AwaitingClear(prior));
    assert_eq!(state.advance(Event::Compared(Ok(()))), Err(Failure::Busy));
    state.advance(Event::Drained(true)).unwrap();
    assert_eq!(state, State::Idle);
}

#[test]
fn still_pending_enable_keeps_the_already_programmed_target() {
    let mut state = State::Idle;
    assert_eq!(
        state.advance(Event::Arm {
            now: 20,
            target: 20
        }),
        Err(Failure::Range)
    );
    state
        .advance(Event::Arm {
            now: 20,
            target: 60,
        })
        .unwrap();
    state.advance(Event::Compared(Ok(()))).unwrap();
    let program = Programming {
        previous: None,
        requested: 60,
        step: ProgramStep::Enable,
    };
    assert_eq!(state, State::Programming(program));
    assert_eq!(state.advance(Event::Compared(Ok(()))), Err(Failure::Busy));
    assert_eq!(
        state.advance(Event::Enabled(false)),
        Err(Failure::Unconfirmed)
    );
    assert_eq!(state, State::Uncertain(Effect::Programming(program)));
    assert_eq!(state.advance(Event::Compared(Ok(()))), Err(Failure::Busy));
    state.advance(Event::Enabled(true)).unwrap();
    assert_eq!(state, State::Armed(60));
}

#[test]
fn a_clear_can_only_retry_the_expired_armed_comparison() {
    let replacement = Programming {
        previous: Some(100),
        requested: 80,
        step: ProgramStep::Compare,
    };
    for prior in [
        Prior::Inherited(Some(100)),
        Prior::Inherited(None),
        Prior::Idle,
        Prior::Programming(replacement),
        Prior::Armed(100),
    ] {
        let clear = Clearing {
            prior,
            step: ClearStep::Mask,
        };
        let mut state = State::Clearing(clear);
        let check = |state: State| {
            assert_eq!(state.clearing_prior(), Some(prior));
            assert_eq!(state.deadline(), None);
            if prior == Prior::Armed(100) {
                assert_eq!(state.prepare_retry(100, 100), Err(Failure::Range));
                assert!(state.prepare_retry(100, 110).is_ok());
            } else {
                assert_eq!(state.prepare_retry(100, 110), Err(Failure::Busy));
            }
        };
        check(state);
        assert_eq!(
            state.advance(Event::Masked(false)),
            Err(Failure::Unconfirmed)
        );
        check(state);
        state.advance(Event::Masked(true)).unwrap();
        check(state);
        for failure in [Failure::Firmware(-2), Failure::Unconfirmed] {
            assert_eq!(state.advance(Event::Compared(Err(failure))), Err(failure));
            check(state);
        }
        state.advance(Event::Compared(Ok(()))).unwrap();
        assert_eq!(state.advance(Event::Drained(false)), Err(Failure::Busy));
        check(state);
        state.advance(Event::Drained(true)).unwrap();
        assert_eq!(state, State::Idle);
        assert_eq!(state.clearing_prior(), None);
        assert_eq!(state.prepare_retry(100, 110), Err(Failure::Busy));
    }
}
