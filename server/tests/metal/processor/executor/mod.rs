//! Host inputs for production processor-local synchronization.

use super::{Executor, LocalStorage};
use crate::metal::{processor::treaty::local::LocalAddress, sync::treaty::Supply};
use core::{
    cell::{Cell, OnceCell},
    ptr,
};
use metal::processor::Masking;
use std::boxed::Box;

pub(super) struct Storage {
    pub(super) executor: Executor,
}

impl Storage {
    pub(super) const fn new() -> Self {
        Self {
            executor: Executor::new(),
        }
    }
}

std::thread_local! {
    static LOCAL: OnceCell<&'static Storage> = const { OnceCell::new() };
    static MASKED: Cell<bool> = const { Cell::new(false) };
}

fn material<const N: usize>() -> &'static Storage {
    // This fixture owns the leaked local record and its original fixed
    // nodes for the entire test thread. No rebinding is allowed.
    unsafe {
        Box::leak(Box::new(LocalStorage::<N>::new(Supply::new())))
            .material()
            .bind()
    }
}

pub(crate) fn supply<const N: usize>() {
    LOCAL.with(|local| {
        assert!(
            local.get().is_none(),
            "test supply must precede local admission"
        );
        assert!(local.set(material::<N>()).is_ok());
    });
}

// This controlled input locates only the current test thread's resident storage.
unsafe impl LocalAddress for Native {
    type Storage = Storage;

    fn address() -> usize {
        LOCAL.with(|local| {
            let processor = local.get_or_init(material::<5>);
            ptr::from_ref(*processor).expose_provenance()
        })
    }
}

#[derive(Clone, Copy)]
pub(super) struct Mask(bool);

pub(super) struct Native;

// Each test thread owns its original mask; production nesting is unchanged.
unsafe impl Masking for Native {
    type Mask = Mask;

    unsafe fn mask() -> Self::Mask {
        MASKED.with(|masked| Mask(masked.replace(true)))
    }

    unsafe fn restore(Mask(saved): Self::Mask) {
        MASKED.with(|masked| {
            assert!(masked.replace(saved));
        });
    }
}

#[test]
fn cooperative_switch_requires_no_local_participation() {
    use crate::metal::{
        processor::treaty::can_switch,
        sync::treaty::{LeafLock, TurnLock},
    };

    assert!(can_switch());
    let turn = TurnLock::new(());
    turn.acquire(|_| assert!(!can_switch())).unwrap();
    assert!(can_switch());

    let leaf = LeafLock::new(());
    leaf.attempt(|_| assert!(!can_switch())).unwrap();
    assert!(can_switch());
}

#[test]
fn machine_protection_holds_the_original_mask_without_lock_participation() {
    use crate::metal::processor::treaty::{can_switch, protect};

    for original in [false, true] {
        MASKED.set(original);
        let local = super::ordinary_local().unwrap();
        assert_eq!(local.protection().depth(), None);
        let first = protect().unwrap();
        assert_eq!(local.protection().depth(), Some(1));
        let second = protect().unwrap();
        assert_eq!(local.protection().depth(), Some(2));
        assert!(MASKED.get());
        assert!(!can_switch());
        assert_eq!(local.protection().depth(), Some(2));

        drop(first);
        assert_eq!(local.protection().depth(), Some(1));
        assert!(MASKED.get());
        assert!(!can_switch());

        drop(second);
        assert_eq!(local.protection().depth(), None);
        assert_eq!(MASKED.get(), original);
        assert!(can_switch());
        assert_eq!(local.protection().depth(), None);
        assert_eq!(MASKED.get(), original);
    }
}

#[test]
fn acquisition_uses_the_nodes_supplied_to_this_processor() {
    use crate::metal::sync::treaty::{
        TurnAcquireError, TurnLock, TurnMode, TurnWorkspace, turn_capacity,
    };

    std::thread::spawn(|| {
        supply::<1>();
        assert_eq!(turn_capacity(), Some(1));
        let first = TurnLock::new(0);
        let second = TurnLock::new(0);
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&first).unwrap();
        plan.insert(&second).unwrap();
        assert_eq!(
            plan.acquire(TurnMode::Slow, |_| ()),
            Err(TurnAcquireError::Capacity)
        );
        assert_eq!(first.acquire(|value| *value), Ok(0));
    })
    .join()
    .unwrap();
}
