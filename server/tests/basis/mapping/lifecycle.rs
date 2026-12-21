use super::{ViewPhase, ViewStage};
use crate::basis::mapping::memo::Memo;
use crate::utils::identity::treaty::Slot;
use crate::utils::index::list::Members;
use limen_treaty::model::{NestAddress, NestRange};
use std::boxed::Box;

#[test]
fn protection_commit_returns_the_original_material() {
    let mut stage = ViewStage::Installing;
    let material = Box::new(7_u64);
    let original = core::ptr::from_ref(material.as_ref());

    assert_eq!(stage.phase(), ViewPhase::Installing);
    stage.activate();
    stage.begin_protection(material);
    assert_eq!(stage.phase(), ViewPhase::Protecting);
    assert_eq!(
        core::ptr::from_ref(stage.target().unwrap().as_ref()),
        original
    );

    let committed = stage.complete_protection();
    assert_eq!(core::ptr::from_ref(committed.as_ref()), original);
    assert_eq!(stage.phase(), ViewPhase::Active);
    assert!(stage.target().is_none());
}

fn interval() -> Memo {
    let range = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
    Memo::new(range, metal::model::ByteOffset::new(0))
}

#[test]
fn memo_closure_keeps_interrupted_protection_until_settlement() {
    let mut memo = interval();
    assert_eq!(memo.views.insert_after_head(Slot::new(1).unwrap()), None);
    let mut first = ViewStage::Installing;
    let mut second = ViewStage::<Box<u64>>::Installing;
    let material = Box::new(11_u64);
    let original = core::ptr::from_ref(material.as_ref());

    assert!(memo.admits_project());
    assert_eq!(
        memo.views.insert_after_head(Slot::new(2).unwrap()),
        Slot::new(1)
    );
    assert_eq!(memo.view_counts(), (2, 2));
    assert!(memo.admits_project());
    first.activate();
    first.begin_protection(material);

    memo.close();
    assert!(!memo.admits_project());
    assert_eq!(memo.view_counts(), (2, 2));

    assert!(first.remove());
    memo.begin_removal();
    assert_eq!(first.phase(), ViewPhase::Removing);
    assert_eq!(
        core::ptr::from_ref(first.target().unwrap().as_ref()),
        original
    );
    assert!(!first.remove());
    assert_eq!(memo.view_counts(), (1, 2));

    assert!(second.remove());
    memo.begin_removal();
    assert_eq!(memo.view_counts(), (0, 2));
    assert!(!memo.admits_project());

    drop(second);
    memo.settle_view(Slot::new(2).unwrap(), None);
    assert_eq!(memo.views.head(), Slot::new(1));
    assert_eq!(memo.view_counts(), (0, 1));
    assert_eq!(
        core::ptr::from_ref(first.target().unwrap().as_ref()),
        original
    );
    drop(first);
    memo.settle_view(Slot::new(1).unwrap(), None);
    assert_eq!(memo.view_counts(), (0, 0));
    assert_eq!(memo.views.head(), None);
    assert!(!memo.admits_project());
}

#[test]
fn removing_the_last_view_closes_admission_before_retirement() {
    let mut memo = interval();
    assert_eq!(memo.views.insert_after_head(Slot::new(1).unwrap()), None);
    let mut stage = ViewStage::<()>::Installing;

    assert!(memo.admits_project());
    assert!(stage.remove());
    memo.begin_removal();
    assert_eq!(memo.views.head(), Slot::new(1));
    assert!(!memo.admits_project());
    assert_eq!(memo.view_counts(), (0, 1));
    memo.settle_view(Slot::new(1).unwrap(), None);
    assert_eq!(memo.view_counts(), (0, 0));
    assert_eq!(memo.views.head(), None);
    assert!(!memo.admits_project());
}

#[test]
fn removing_the_first_view_keeps_the_next_admitted_member() {
    let mut memo = interval();
    let mut deck = Members::new();
    assert_eq!(memo.views.insert_after_head(Slot::new(1).unwrap()), None);
    assert_eq!(deck.prepend(Slot::new(1).unwrap()), None);
    assert_eq!(
        memo.views.insert_after_head(Slot::new(2).unwrap()),
        Slot::new(1)
    );
    assert_eq!(deck.prepend(Slot::new(3).unwrap()), Slot::new(1));
    memo.begin_removal();
    assert!(memo.admits_project());
    assert_eq!(memo.view_counts(), (1, 2));
    assert_eq!(memo.views.head(), Slot::new(1));
    assert_eq!(deck.head(), Slot::new(3));
    memo.settle_view(Slot::new(1).unwrap(), Slot::new(2));
    deck.unlink(Slot::new(1).unwrap(), None);
    assert_eq!(memo.view_counts(), (1, 1));
    assert_eq!(memo.views.head(), Slot::new(2));
    assert_eq!(deck.head(), Slot::new(3));
    assert!(memo.admits_project());
}

#[test]
fn only_the_original_access_pair_can_change_a_protection_revision() {
    use super::revision::{check_change, successor};
    use crate::basis::mapping::Error;
    use crate::basis::material::Rights;
    let read = Rights::READ;
    let write = Rights::READ_WRITE;
    let execute = Rights::READ_EXECUTE;
    let rights = [read, write, execute, Rights::WRITE, Rights::EXECUTE];
    for current in rights {
        for target in rights {
            for replacing in [false, true] {
                let legal = [
                    (write, read, false),
                    (execute, read, false),
                    (read, write, true),
                    (read, execute, true),
                ];
                let expected = if legal.contains(&(current, target, replacing)) {
                    Ok(())
                } else {
                    Err(Error::Scope)
                };
                assert_eq!(check_change(current, target, replacing), expected);
            }
        }
    }
    assert_eq!(successor(u64::MAX - 1), Ok(u64::MAX));
    assert_eq!(successor(u64::MAX), Err(Error::Exhausted));
}

#[test]
fn projection_preserves_target_presence_through_interrupted_protection() {
    let revision = u64::MAX - 1;
    for pending in [None, Some(None), Some(Some(17_u64))] {
        let mut stage = ViewStage::Installing;
        let project = |stage: &ViewStage<Box<Option<u64>>>| stage.project(|material| **material);
        assert_eq!(project(&stage), ViewStage::Installing);
        stage.activate();
        assert_eq!(project(&stage), ViewStage::Active);
        if let Some(material) = pending {
            stage.begin_protection(Box::new(material));
            assert_eq!(project(&stage), ViewStage::Protecting(material));
        }
        let before = project(&stage);
        assert!(stage.remove());
        let after = project(&stage);
        assert_eq!(after, ViewStage::Removing(pending));
        // Narrowing has no replacement access, but its target still
        // invalidates a discovery made against the active revision.
        assert_eq!(stage.retains_target(ViewPhase::Active), pending.is_none());
        assert!(stage.retains_target(before.phase()));
        assert!(!stage.remove());
        assert_eq!(after, project(&stage));
        assert_eq!(before.protection(revision), after.protection(revision));
        assert_eq!(
            after.protection(revision),
            pending.as_ref().map(|key| (u64::MAX, key))
        );
        assert_eq!(stage.target().map(|material| **material), pending);
    }
}

#[test]
fn rediscovery_rejects_a_new_target_even_after_an_immediate_close() {
    let revision = u64::MAX - 1;
    for interrupted in [false, true] {
        let mut stage = ViewStage::Installing;
        let initial = stage.phase();
        stage.activate();
        let active = stage.phase();
        assert!(stage.retains_target(initial));
        assert_eq!(stage.protection(revision), None);
        stage.begin_protection(17);
        let changing = stage.phase();
        assert_eq!(stage.protection(revision), Some((u64::MAX, &17)));
        assert!(!stage.retains_target(initial));
        assert!(!stage.retains_target(active));
        assert!(stage.retains_target(changing));
        if interrupted {
            assert!(stage.remove());
            assert!(stage.retains_target(changing));
            assert!(stage.retains_target(ViewPhase::Removing));
            assert!(!stage.retains_target(active));
            assert_eq!(stage.protection(revision), Some((u64::MAX, &17)));
            assert_eq!(stage.target(), Some(&17));
            assert!(!stage.remove());
        } else {
            assert_eq!(stage.complete_protection(), 17);
            assert!(!stage.retains_target(changing));
            assert_eq!(stage.protection(u64::MAX), None);
            assert!(stage.remove());
            assert_eq!(stage.protection(u64::MAX), None);
        }
    }
}
