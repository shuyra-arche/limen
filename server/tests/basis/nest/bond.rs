//! User visibility survives as a local Deck key while the Span holds its Nest.
use super::{DeckId, Error, Key, NestId, Privilege, Slot, visibility};
use crate::utils::identity::treaty::Generation;

#[test]
fn an_appointed_user_deck_cannot_follow_a_reused_position_or_a_foreign_parent() {
    let first = Generation::FIRST;
    let next = Generation::next(Some(first)).unwrap();
    let nest = NestId {
        scope: 3,
        generation: first,
    };
    let key = Key::new((), Slot::new(0).unwrap(), first);
    let original = DeckId::at(nest, key);
    assert_eq!(visibility(None, nest, original), Ok(Privilege::Kernel));
    assert_eq!(visibility(Some(key), nest, original), Ok(Privilege::User));
    for peer in [
        DeckId::at(nest, Key::new((), key.slot(), next)),
        DeckId::at(nest, Key::new((), Slot::new(1).unwrap(), first)),
    ] {
        assert_eq!(visibility(Some(key), nest, peer), Err(Error::Scope));
        assert_eq!(visibility(None, nest, peer), Ok(Privilege::Kernel));
    }
    for foreign in [
        NestId { scope: 4, ..nest },
        NestId {
            generation: next,
            ..nest
        },
    ] {
        let peer = DeckId::at(foreign, key);
        assert_eq!(visibility(Some(key), nest, peer), Err(Error::Scope));
        assert_eq!(visibility(None, nest, peer), Err(Error::Scope));
    }
}
