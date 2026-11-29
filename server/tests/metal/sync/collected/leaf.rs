use limen_server::metal::sync::treaty::{LeafError, LeafLock};

#[test_case]
fn leaf_rejects_reentrant_access_and_releases() {
    let lock = LeafLock::new(0_u64);
    assert_eq!(
        lock.acquire(|value| {
            assert_eq!(lock.attempt(|_| ()), Err(LeafError::Context));
            *value += 1;
            *value
        }),
        Ok(1)
    );
    assert_eq!(lock.attempt(|value| *value), Ok(1));
}
