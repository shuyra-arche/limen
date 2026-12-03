//! Exercise the actual gate-to-control boundary with an owned native tree.

use super::{ContextSlot, Gate, Progress, Residence, Resident};
use crate::{
    basis::{
        nest::{ContextId, ContextPermit, Error, Nest},
        pend::HoldingAccess,
    },
    metal::sync::treaty::TurnMode::Fast,
};

/// Close between the common gate and the original control's native step.
/// Both orderings use the same claimed source, native control and exact root.
///
/// # Safety
/// The caller retains the real working mappings required by ContextSlot::advance
/// and has no users or projections in this newly claimed Context.
pub unsafe fn close_installation(
    nest: &'static Nest,
    slot: &'static ContextSlot,
    id: ContextId,
    close: HoldingAccess<ContextPermit>,
    claim_first: bool,
) {
    // Binding is private preparation. No native installation has been claimed.
    assert_eq!(unsafe { slot.advance(id, Fast) }, Ok(Progress::Pending));
    let (original, root_id) = {
        let mut local = slot.resident.try_borrow_mut().unwrap();
        let Resident { owner, control, .. } = &mut *local;
        let owner = owner.as_ref().unwrap();
        assert!(control.installed().is_none());
        let root = control.root_id().unwrap();
        if claim_first {
            assert!(matches!(owner.gate(control, None), Ok(Gate::Open)));
        }
        (owner.binding.original, root)
    };
    nest.shut_context_authorized(close, Fast).unwrap();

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
        original
            .source
            .state
            .acquire(|state| {
                assert_eq!(state.original, Some(original.id));
                assert!(matches!(state.residence, Some(Residence::Withdrawing(_))));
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
        .state
        .acquire(|state| {
            assert_eq!(state.original, Some(original.id));
            let Some(Residence::Returned(tree)) = &state.residence else {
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
pub fn check_closed_qualification(nest: &'static Nest, slot: &'static ContextSlot, id: ContextId) {
    assert_eq!(
        nest.observe(id.nest()).unwrap().phase,
        crate::basis::nest::Phase::Open
    );
    assert_eq!(
        nest.observe_context(id).unwrap().phase,
        crate::basis::nest::Phase::Open
    );
    let mut local = slot.resident.try_borrow_mut().unwrap();
    let Resident { owner, control, .. } = &mut *local;
    let owner = owner.as_ref().unwrap();
    let root = control.root_id().unwrap();
    assert!(control.installed().is_none());
    assert!(matches!(owner.gate(control, None), Ok(Gate::Closed)));
    assert!(control.installed().is_none());
    assert_eq!(control.root_id(), Some(root));
    let original = owner.binding.original;
    original
        .source
        .state
        .acquire(|state| {
            assert_eq!(state.original, Some(original.id));
            assert!(matches!(state.residence, Some(Residence::Withdrawing(_))));
        })
        .unwrap();
}
