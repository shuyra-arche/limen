//! Exercise the actual gate-to-control boundary with an owned native tree.

use super::{Binding, DeckSlot, Gate, Progress, Residence, Resident};
use crate::{
    basis::{
        mapping::{DeckId, DeckPermit, Error, NestStorage},
        pend::HoldingAccess,
    },
    utils::sync::treaty::TurnMode::Fast,
};

pub fn check_replaced_binding(old: Binding, current: Binding) {
    assert_eq!(old.deck(), current.deck());
    assert_eq!(
        old.source.storage as *const _,
        current.source.storage as *const _
    );
    assert!(old != current);
    assert_ne!(old.link(), current.link());
    assert_eq!(old.native(), Err(Error::Gone));
    let native = current.native().unwrap();
    assert!(native.is_current());
    let mut work = super::TurnWorkspace::<3>::new();
    let mut plan = work.plan();
    current.plan(&mut plan).unwrap();
    plan.acquire(Fast, |held| {
        assert_eq!(old.check_admission(held), Err(Error::Gone));
        assert_eq!(old.check_execution(held), Err(Error::Gone));
        assert_eq!(current.check_admission(held), Ok(native));
        assert_eq!(current.check_execution(held), Ok(native));
    })
    .unwrap();
}

pub fn check_unchanged_binding(old: Binding, current: Binding) {
    assert_eq!(old.deck(), current.deck());
    assert!(core::ptr::eq(old.source.storage, current.source.storage));
    assert!(old == current);
    assert_eq!(old.link(), current.link());
    let installed = old.native().unwrap();
    assert_eq!(current.native(), Ok(installed));
    assert!(installed.is_current());
}

/// Close between the common gate and the original control's native step.
/// Both orderings use the same claimed source, native control and exact root.
///
/// # Safety
/// The caller retains the real working mappings required by DeckSlot::advance
/// and has no users or projections in this newly claimed Context.
pub unsafe fn close_installation(
    nest: &'static NestStorage,
    slot: &'static DeckSlot,
    id: DeckId,
    close: HoldingAccess<DeckPermit>,
    claim_first: bool,
) {
    // Binding is private preparation. No native installation has been claimed.
    assert_eq!(unsafe { slot.advance(id, Fast) }, Ok(Progress::Pending));
    let (original, root_id) = {
        let mut local = slot.resident.try_borrow_mut().unwrap();
        let Resident { owner, control, .. } = &mut *local;
        let owner = owner.as_ref().unwrap();
        assert!(control.installed().is_none());
        let processor = control.processor().expect("original processor");
        assert_eq!(owner.observe(), Ok(super::Use::Starting(processor)));
        let root = control.root_id().unwrap();
        if claim_first {
            assert!(matches!(owner.gate(control, None), Ok(Gate::Open)));
        }
        (*owner, root)
    };
    // A still-unconfirmed installation cannot enter the quiescent path,
    // including when its native step has already been claimed.
    assert_eq!(slot.begin_withdrawal(id, Fast), Err(Error::Busy));
    nest.close_deck_authorized(close, Fast).unwrap();

    if claim_first {
        // The gate accepted this exact step before close. Rechecking the now
        // closed gate must retain that claim, finish its real switch and refuse
        // an Installed report. A sampled bool cannot preserve this obligation.
        assert_eq!(unsafe { slot.advance(id, Fast) }, Ok(Progress::Pending));
        let local = slot.resident.try_borrow().unwrap();
        let root = local
            .control
            .installed()
            .expect("accepted original installation");
        let (installed, current) = root.installed().expect("native switch readback");
        assert_eq!(installed, root_id);
        assert!(current.is_current());
        assert_eq!(local.control.processor(), Some(current.processor()));
        assert_eq!(
            original.observe(),
            Ok(super::Use::Withdrawing(current.processor()))
        );
        original
            .source
            .storage
            .state
            .acquire(|state| {
                let state = original.current(state).unwrap();
                assert!(matches!(state.residence, Residence::Withdrawing(_)));
            })
            .unwrap();
    } else {
        // Close won before any installation step was claimed. The original
        // prepared root is returned directly, without an intervening switch.
        assert_eq!(unsafe { slot.advance(id, Fast) }, Ok(Progress::Returned));
    }

    if claim_first {
        assert!((0..8).any(|_| {
            let progress = unsafe { slot.advance(id, Fast) }.unwrap();
            assert_ne!(progress, Progress::Installed);
            progress == Progress::Returned
        }));
    }
    original
        .source
        .storage
        .state
        .acquire(|state| {
            let state = original.current(state).unwrap();
            let Residence::Returned(tree) = &state.residence else {
                panic!("original source retains the returned tree")
            };
            assert_eq!(tree.id(), root_id);
        })
        .unwrap();
    assert_eq!(unsafe { slot.advance(id, Fast) }, Err(Error::Gone));
}

/// Qualification closure alone rejects the next step while the logical
/// Context and Nest remain open. Leave the exact original tree in place so
/// the existing parent-close scenario can settle its original obligations.
pub fn check_closed_qualification(nest: &'static NestStorage, slot: &'static DeckSlot, id: DeckId) {
    assert_eq!(
        nest.locate(id.nest()).observe().unwrap().phase,
        crate::basis::mapping::Phase::Living
    );
    assert_eq!(
        nest.observe_deck(id).unwrap().phase,
        crate::basis::mapping::Phase::Living
    );
    let mut local = slot.resident.try_borrow_mut().unwrap();
    let Resident { owner, control, .. } = &mut *local;
    let owner = owner.as_ref().unwrap();
    let root = control.root_id().unwrap();
    assert!(control.installed().is_none());
    assert!(matches!(owner.gate(control, None), Ok(Gate::Closed)));
    assert!(control.installed().is_none());
    assert_eq!(control.root_id(), Some(root));
    let original = *owner;
    original
        .source
        .storage
        .state
        .acquire(|state| {
            let state = original.current(state).unwrap();
            assert!(matches!(state.residence, Residence::Withdrawing(_)));
        })
        .unwrap();
}
