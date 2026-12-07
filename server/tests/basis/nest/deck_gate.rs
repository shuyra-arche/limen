use super::{DeckGate, Error, Phase};

#[test]
fn deck_waits_for_both_original_seat_obligations_before_draining() {
    let mut deck = DeckGate::new();
    assert_eq!(deck.begin_drain(), Err(Error::State));
    deck.prepare();
    deck.publish();
    deck.prepare();
    deck.close();

    assert_eq!(deck.begin_drain(), Ok(Phase::Shutting));
    assert_eq!(deck.check_draining(), Err(Error::Busy));
    deck.cancel();
    assert_eq!(deck.begin_drain(), Ok(Phase::Shutting));
    assert_eq!((deck.prepared, deck.published), (0, 1));

    deck.consume();
    assert_eq!(deck.check_draining(), Err(Error::Busy));
    assert_eq!(deck.begin_drain(), Ok(Phase::Draining));
    assert_eq!(deck.check_draining(), Ok(()));
    deck.close();
    assert_eq!(deck.phase(), Phase::Draining);
}
