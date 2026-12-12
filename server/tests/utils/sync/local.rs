//! A thread owns the fixed CPU-local participation and native mask in Host tests.
use super::Supply;
use core::{
    any::Any,
    cell::{Cell, OnceCell},
};
use metal::processor::{LocalProtection, Masking, treaty::LocalSupply};
use std::boxed::Box;

struct Storage {
    record: &'static dyn Any,
    machine: LocalProtection<Native>,
}
impl Storage {
    fn protection(&'static self) -> metal::processor::ProtectionSource<'static> {
        self.machine.source()
    }
}
pub(in crate::utils::sync) struct Protection {
    storage: &'static Storage,
    machine: metal::processor::Protection<'static>,
}
impl Protection {
    pub(in crate::utils::sync) fn participant<T: Any>(&self) -> Option<&'static T> {
        self.storage.record.downcast_ref()
    }
}
fn ordinary_local() -> Option<&'static Storage> {
    LOCAL.with(|local| Some(*local.get_or_init(material::<5>)))
}
pub(in crate::utils::sync) fn protect() -> Option<Protection> {
    let storage = ordinary_local()?;
    Some(Protection {
        storage,
        machine: unsafe { storage.machine.acquire() },
    })
}
fn can_switch() -> bool {
    protect().is_some_and(|p| p.machine.is_outer())
}

std::thread_local! {
    static LOCAL: OnceCell<&'static Storage> = const { OnceCell::new() };
    static MASKED: Cell<bool> = const { Cell::new(false) };
}

fn material<const N: usize>() -> &'static Storage {
    // This fixture owns the leaked local record and its original fixed
    // nodes for the entire test thread. No rebinding is allowed.
    Box::leak(Box::new(Storage {
        record: unsafe { Box::leak(Box::new(Supply::<N>::new())).bind() },
        machine: LocalProtection::new(),
    }))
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
    use crate::utils::sync::treaty::{LeafLock, TurnLock};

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
    for original in [false, true] {
        MASKED.set(original);
        let local = ordinary_local().unwrap();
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
    use crate::utils::sync::treaty::{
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

#[test]
fn deferred_capacity_rejection_survives_duplicates_but_not_a_fresh_plan() {
    use crate::utils::sync::treaty::{TurnAcquireError, TurnLock, TurnMode, TurnWorkspace};

    let first = TurnLock::new(());
    let second = TurnLock::new(());
    let mut workspace = TurnWorkspace::<1>::new();
    let mut plan = workspace.plan();
    plan.include(&first);
    plan.include(&second);
    plan.include(&first);
    assert_eq!(
        plan.acquire(TurnMode::Fast, |_| panic!("entered a partial plan")),
        Err(TurnAcquireError::Capacity),
    );
    let mut plan = workspace.plan();
    plan.include(&second);
    plan.include(&second);
    assert_eq!(plan.acquire(TurnMode::Fast, |_| ()), Ok(()));
}
