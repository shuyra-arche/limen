//! The order of original positions is independent of their payload and reuse.
use super::{Fifo, Members, Neighbours};
use std::vec::Vec;

#[test]
fn arbitrary_unlink_and_reuse_match_the_remaining_fifo() {
    const N: usize = 4;
    fn links(bank: &mut [Neighbours<usize>; N], key: usize) -> &mut Neighbours<usize> {
        &mut bank[key]
    }

    // Each step either appends an absent position or removes that exact
    // member. Eight steps include a full admission and every removal order.
    for mut sequence in 0..N.pow(8) {
        let mut bank = [Neighbours::EMPTY; N];
        let mut fifo = Fifo::new();
        let mut order = Vec::with_capacity(N);
        for _ in 0..8 {
            let key = sequence % N;
            sequence /= N;
            if let Some(index) = order.iter().position(|member| *member == key) {
                fifo.unlink(&mut bank, key, links);
                order.remove(index);
            } else {
                bank[key] = fifo.append(&mut bank, key, links);
                order.push(key);
            }
            assert_eq!(fifo.is_empty(), order.is_empty());
            assert_eq!(fifo.first(), order.first().copied());
            assert_eq!(fifo.last(), order.last().copied());
            let mut previous = None;
            let mut cursor = fifo.first();
            for &expected in &order {
                assert_eq!(cursor, Some(expected));
                assert_eq!(bank[expected].previous, previous);
                previous = cursor;
                cursor = bank[expected].next;
            }
            assert_eq!(cursor, None);
        }
    }
}

#[test]
fn two_orders_can_share_a_bank_without_moving_the_stable_head() {
    type Bank = [[Neighbours<usize>; 2]; 4];
    fn left(bank: &mut Bank, key: usize) -> &mut Neighbours<usize> {
        &mut bank[key][0]
    }
    fn right(bank: &mut Bank, key: usize) -> &mut Neighbours<usize> {
        &mut bank[key][1]
    }

    let mut bank = [[Neighbours::EMPTY; 2]; 4];
    let mut stable = Members::<usize>::new();
    let mut newest = Members::new();
    for id in 0..4 {
        let before = stable.insert_after_head(id);
        let after = before.and_then(|head| bank[head][0].next);
        bank[id][0] = Neighbours::insert(&mut bank, id, before, after, left);
        let after = newest.prepend(id);
        bank[id][1] = Neighbours::insert(&mut bank, id, None, after, right);
    }
    assert_eq!(stable.head(), Some(0));
    assert_eq!(newest.head(), Some(3));
    for (id, first, last) in [
        (2, Some(0), Some(3)),
        (0, Some(3), Some(3)),
        (3, Some(1), Some(1)),
        (1, None, None),
    ] {
        let [a, b] = bank[id];
        a.unlink(&mut bank, id, left);
        stable.unlink(id, a.next);
        assert_eq!(stable.head(), first);
        assert_eq!(stable.len() + 1, newest.len());
        b.unlink(&mut bank, id, right);
        newest.unlink(id, b.next);
        assert_eq!(newest.head(), last);
        assert_eq!(stable.len(), newest.len());
    }
    assert!(stable.is_empty());
    assert!(newest.is_empty());
}

#[test]
fn neither_a_missing_head_nor_a_zero_count_alone_allows_reclamation() {
    // These inconsistent states are not constructible by the endpoint
    // protocol. Test both rejection cases at its final settlement guard.
    assert!(
        !Members {
            head: Some(7),
            len: 0
        }
        .is_empty()
    );
    assert!(!Members::<usize> { head: None, len: 1 }.is_empty());
}
