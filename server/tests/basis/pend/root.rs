//! Authorization and retirement are deliberately different boundaries.
use super::*;
use crate::utils::sync::local;
use core::num::NonZeroU64;
use std::boxed::Box;

fn last_publications(mut root: Root, capacity: usize) {
    let before = NonZeroU64::new(u64::from(u32::MAX) - 2).unwrap();
    root.0.get_mut().publication.generation = Some(Generation::try_from(before).unwrap());
    let root = Box::leak(Box::new(root));
    let gate = Box::leak(Box::new(DistributionGate::new()));
    gate.open(Generation::FIRST);
    let mut work = TurnWorkspace::<1>::new();
    let mut plan = work.plan();
    root.plan(&mut plan);
    let first = plan
        .acquire(TurnMode::Slow, |held| {
            let candidate = root.candidate(held).unwrap();
            assert_eq!(candidate.check(held, false), Err(Error::Receiver));
            assert_eq!(
                root.check_capacity(held, capacity + 1),
                Err(Error::Capacity)
            );
            root.check_capacity(held, capacity).unwrap();
            let first = root.publish(held, gate, Generation::FIRST).unwrap();
            assert!(first == candidate);
            first.check_distribution(held).unwrap();
            assert_eq!(root.candidate(held).err(), Some(Error::Installed));
            first
        })
        .unwrap();
    let next_home = Generation::next(Some(Generation::FIRST)).unwrap();
    gate.shut();
    gate.open(next_home);
    assert!(first.usable().unwrap());

    let mut plan = work.plan();
    first.plan(&mut plan);
    let last = plan
        .acquire(TurnMode::Slow, |held| {
            // Even a still-unsealed root cannot use a reopened directory.
            assert_eq!(
                first.check_distribution(held),
                Err(Error::DistributionClosed)
            );
            first.check(held, false).unwrap();
            assert_eq!(first.retire(held), Err(Error::References));
            first.revoke(held).unwrap();
            first.seal(held).unwrap();
            assert_eq!(first.check(held, false), Err(Error::Revoked));
            first.retire(held).unwrap();
            assert_eq!(first.check_reclaim(held), Err(Error::Receiver));
            let last = root.publish(held, gate, next_home).unwrap();
            assert_eq!(last.0.generation, Generation::LAST);
            assert_eq!(first.revoke(held), Err(Error::Receiver));
            last.check_distribution(held).unwrap();
            last.seal(held).unwrap();
            last.seal(held).unwrap();
            last.check(held, false).unwrap();
            assert_eq!(
                last.check_distribution(held),
                Err(Error::DistributionClosed)
            );
            last
        })
        .unwrap();
    assert!(!first.usable().unwrap());
    assert!(last.usable().unwrap());

    let mut plan = work.plan();
    last.plan(&mut plan);
    plan.acquire(TurnMode::Slow, |held| {
        last.revoke(held).unwrap();
        assert_eq!(last.check_distribution(held), Err(Error::Revoked));
        last.check_reclaim(held).unwrap();
        last.retire(held).unwrap();
        assert_eq!(last.check_reclaim(held), Err(Error::Receiver));
        assert_eq!(root.candidate(held).err(), Some(Error::IdentityExhausted));
    })
    .unwrap();
    assert!(!last.usable().unwrap());
}

#[test]
fn directory_reuse_seal_and_final_revocation_preserve_each_root_boundary() {
    local::supply::<4>();
    last_publications(Root::new(), 4);
    last_publications(
        Root::supplied(Box::leak(Box::new(RootIndex::<9>::new()))),
        9,
    );
}
