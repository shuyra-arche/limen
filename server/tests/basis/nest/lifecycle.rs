use super::{ProjectionPhase, ProjectionStage};
use crate::basis::nest::{
    Error,
    address::mapping::{MappingViews, MemoPhase},
};
use std::boxed::Box;

#[test]
fn protection_commit_returns_the_original_material() {
    let mut stage = ProjectionStage::Installing;
    let material = Box::new(7_u64);
    let original = core::ptr::from_ref(material.as_ref());

    assert_eq!(stage.phase(), ProjectionPhase::Installing);
    stage.activate();
    stage.begin_protection(material);
    assert_eq!(stage.phase(), ProjectionPhase::Protecting);
    assert_eq!(
        core::ptr::from_ref(stage.target().unwrap().as_ref()),
        original
    );

    let committed = stage.complete_protection();
    assert_eq!(core::ptr::from_ref(committed.as_ref()), original);
    assert_eq!(stage.phase(), ProjectionPhase::Active);
    assert!(stage.target().is_none());
}

#[test]
fn mapping_closure_keeps_interrupted_protection_until_settlement() {
    let mut views = MappingViews::first();
    let mut first = ProjectionStage::Installing;
    let mut second = ProjectionStage::<Box<u64>>::Installing;
    let material = Box::new(11_u64);
    let original = core::ptr::from_ref(material.as_ref());

    assert_eq!(views.phase(), MemoPhase::Open);
    views.retain().unwrap();
    assert_eq!(views.counts(), (2, 2));
    assert!(views.admits_project());
    first.activate();
    first.begin_protection(material);

    views.close();
    assert_eq!(views.phase(), MemoPhase::Closing);
    assert_eq!(views.retain(), Err(Error::Shut));
    assert!(!views.admits_project());
    assert_eq!(views.counts(), (2, 2));

    assert!(first.remove());
    views.begin_removal();
    assert_eq!(first.phase(), ProjectionPhase::Removing);
    assert_eq!(
        core::ptr::from_ref(first.target().unwrap().as_ref()),
        original
    );
    assert!(!first.remove());
    assert_eq!(views.counts(), (1, 2));

    assert!(second.remove());
    views.begin_removal();
    assert_eq!(views.counts(), (0, 2));
    assert!(!views.admits_project());

    drop(second);
    views.settle();
    assert_eq!(views.counts(), (0, 1));
    assert_eq!(
        core::ptr::from_ref(first.target().unwrap().as_ref()),
        original
    );
    drop(first);
    views.settle();
    assert_eq!(views.counts(), (0, 0));
    assert_eq!(views.phase(), MemoPhase::Settled);
}

#[test]
fn removing_the_last_view_closes_admission_before_retirement() {
    let mut views = MappingViews::first();
    let mut stage = ProjectionStage::<()>::Installing;

    assert!(views.admits_project());
    assert!(stage.remove());
    views.begin_removal();
    assert_eq!(views.phase(), MemoPhase::Retiring);
    assert_eq!(views.retain(), Err(Error::Shut));
    assert!(!views.admits_project());
    assert_eq!(views.counts(), (0, 1));
    views.settle();
    assert_eq!(views.counts(), (0, 0));
    assert_eq!(views.phase(), MemoPhase::Settled);
    assert_eq!(views.retain(), Err(Error::Shut));
}
