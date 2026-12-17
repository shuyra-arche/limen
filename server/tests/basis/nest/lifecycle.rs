use super::{ViewPhase, ViewStage};
use crate::basis::nest::memo::Memo;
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
