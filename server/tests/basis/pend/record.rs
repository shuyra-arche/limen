use super::*;
use std::boxed::Box;

#[test]
fn terminal_generation_cannot_reissue_a_reclaimed_record() {
    let original = Box::leak(Box::new(DirectSlot::new()));
    let original: &'static DirectSlot<u8> = original;
    let issue = || -> Result<_, Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        original.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| original.publish(held, 7))?
    };
    let (first, _) = issue().unwrap();
    first.release().unwrap();
    original.reclaim(first.branch_id(), TurnMode::Slow).unwrap();
    original
        .state
        .acquire(|slot| slot.generation = Some(Generation::LAST))
        .unwrap();
    assert!(matches!(issue(), Err(Error::Exhausted)));
    assert_eq!(first.release(), Err(Error::Exhausted));
    original
        .state
        .acquire(|slot| {
            assert!(slot.ledger.get().is_none());
            assert!(slot.placement.is_vacant());
        })
        .unwrap();
}
