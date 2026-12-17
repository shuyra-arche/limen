use super::{ViewPhase, ViewStage};
use crate::basis::nest::memo::ProjectGate;
use crate::utils::index::list::Members;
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

#[test]
fn memo_closure_keeps_interrupted_protection_until_settlement() {
    let mut gate = ProjectGate::new();
    let mut views = Members::new();
    assert_eq!(views.insert_after_head(1), None);
    let mut first = ViewStage::Installing;
    let mut second = ViewStage::<Box<u64>>::Installing;
    let material = Box::new(11_u64);
    let original = core::ptr::from_ref(material.as_ref());

    assert!(gate.admits(views.len()));
    assert_eq!(views.insert_after_head(2), Some(1));
    assert_eq!(gate.counts(views.len()), (2, 2));
    assert!(gate.admits(views.len()));
    first.activate();
    first.begin_protection(material);

    gate.close();
    assert!(!gate.admits(views.len()));
    assert_eq!(gate.counts(views.len()), (2, 2));

    assert!(first.remove());
    gate.begin_removal(views.len());
    assert_eq!(first.phase(), ViewPhase::Removing);
    assert_eq!(
        core::ptr::from_ref(first.target().unwrap().as_ref()),
        original
    );
    assert!(!first.remove());
    assert_eq!(gate.counts(views.len()), (1, 2));

    assert!(second.remove());
    gate.begin_removal(views.len());
    assert_eq!(gate.counts(views.len()), (0, 2));
    assert!(!gate.admits(views.len()));

    drop(second);
    gate.settle();
    views.unlink(2, None);
    assert_eq!(views.head(), Some(1));
    assert_eq!(gate.counts(views.len()), (0, 1));
    assert_eq!(
        core::ptr::from_ref(first.target().unwrap().as_ref()),
        original
    );
    drop(first);
    gate.settle();
    views.unlink(1, None);
    assert_eq!(gate.counts(views.len()), (0, 0));
    assert_eq!(views.head(), None);
    assert!(!gate.admits(views.len()));
}

#[test]
fn removing_the_last_view_closes_admission_before_retirement() {
    let mut gate = ProjectGate::new();
    let mut views = Members::new();
    assert_eq!(views.insert_after_head(1), None);
    let mut stage = ViewStage::<()>::Installing;

    assert!(gate.admits(views.len()));
    assert!(stage.remove());
    gate.begin_removal(views.len());
    assert_eq!(views.head(), Some(1));
    assert!(!gate.admits(views.len()));
    assert_eq!(gate.counts(views.len()), (0, 1));
    gate.settle();
    views.unlink(1, None);
    assert_eq!(gate.counts(views.len()), (0, 0));
    assert_eq!(views.head(), None);
    assert!(!gate.admits(views.len()));
}

#[test]
fn removing_the_first_view_keeps_the_next_admitted_member() {
    let mut gate = ProjectGate::new();
    let mut memo = Members::new();
    let mut deck = Members::new();
    assert_eq!(memo.insert_after_head(1), None);
    assert_eq!(deck.prepend(1), None);
    assert_eq!(memo.insert_after_head(2), Some(1));
    assert_eq!(deck.prepend(3), Some(1));
    gate.begin_removal(memo.len());
    assert!(gate.admits(memo.len()));
    assert_eq!(gate.counts(memo.len()), (1, 2));
    assert_eq!(memo.head(), Some(1));
    assert_eq!(deck.head(), Some(3));
    gate.settle();
    memo.unlink(1, Some(2));
    deck.unlink(1, None);
    assert_eq!(gate.counts(memo.len()), (1, 1));
    assert_eq!(memo.head(), Some(2));
    assert_eq!(deck.head(), Some(3));
    assert!(gate.admits(memo.len()));
}
