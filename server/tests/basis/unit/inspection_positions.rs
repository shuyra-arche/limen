//! Equal capacity need not imply equal slot selection after two returns.
use super::{Positions, Slot, Slots, Supply};
use std::boxed::Box;

#[test]
fn first_free_and_free_chain_keep_their_original_reuse_order() {
    let storage = Box::leak(Box::new(Supply::<u32, 4>::new()));
    let mut supplied = Positions::<u32, 1>::Supplied(storage.slots());
    let mut local = Positions::<u32, 4>::inline();
    let mut embedded = Slots::<u32, 4>::embedded();
    let keys = core::array::from_fn::<_, 4, _>(|i| Slot::new(i).unwrap());
    for (i, slot) in keys.into_iter().enumerate() {
        assert_eq!(local.vacant(), Some(slot));
        assert_eq!(embedded.vacant(), Some(slot));
        assert_eq!(supplied.vacant(), Some(slot));
        local.insert(slot, i as u32);
        embedded.insert(slot, i as u32);
        supplied.insert(slot, i as u32);
    }
    assert_eq!(local.available(), 0);
    assert_eq!(supplied.available(), 0);
    assert_eq!(embedded.vacant(), None);
    assert_eq!(embedded.len(), 4);
    for slot in [keys[1], keys[3]] {
        assert_eq!(local.remove(slot), slot.index() as u32);
        assert_eq!(embedded.remove(slot), slot.index() as u32);
        assert_eq!(supplied.remove(slot), slot.index() as u32);
    }
    assert_eq!(local.vacant(), Some(keys[1]));
    assert_eq!(embedded.vacant(), Some(keys[3]));
    assert_eq!(supplied.vacant(), Some(keys[3]));
    assert_eq!(local.available(), 2);
    assert_eq!(supplied.available(), 2);
    assert_eq!(embedded.len(), 2);
    embedded.clear();
    assert!(embedded.is_empty());
    assert_eq!(embedded.vacant(), Some(keys[0]));
    for key in keys {
        assert_eq!(embedded.at(key), None);
    }
    assert_eq!(supplied.at(keys[2]), Some(&2));
    assert_eq!(local.at(keys[2]), Some(&2));
}
