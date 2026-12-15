use super::{Effect, Failure, Phase, State};

#[test]
fn the_same_mask_readback_must_not_reopen_a_closing_domain() {
    let mut live = Phase::Open;
    let mut closing = Phase::Shutting(None);
    for phase in [&mut live, &mut closing] {
        phase.hold(Effect::Mask(10));
        assert_eq!(phase.state(), State::Uncertain(Effect::Mask(10)));
        assert_eq!(phase.after_mask(11), Err(Failure::Busy));
    }
    assert_eq!(live.after_mask(10).unwrap().state(), State::Open);
    let resumed = closing.after_mask(10).unwrap();
    assert_eq!(resumed.state(), State::Shutting);
    assert_eq!(resumed.after_mask(10), Err(Failure::Busy));
}

#[test]
fn failed_delivery_recheck_preserves_the_outstanding_source() {
    for effect in [Effect::Mask(10), Effect::Retire(11)] {
        let mut phase = Phase::Shutting(None);
        phase.hold(effect);
        phase.hold(Effect::ShutDelivery);
        assert_eq!(phase.state(), State::Uncertain(effect));
        if effect == Effect::Mask(10) {
            assert_eq!(phase.after_mask(10).unwrap().state(), State::Shutting);
        } else {
            assert_eq!(phase.after_mask(11), Err(Failure::Busy));
        }
    }
}
