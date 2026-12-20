use super::super::*;
use std::boxed::Box;

impl FlatStorage {
    pub(crate) fn recovery_home<const N: usize>() -> (
        crate::basis::cage::CageOwner,
        &'static crate::basis::cage::ObjectSlot<crate::basis::hold::RecoverableObject>,
    ) {
        use crate::basis::cage::{CageStorage, ObjectRoots, ObjectSlot};
        let home = Box::leak(Box::new(CageStorage::new())).create().unwrap();
        let index = Box::leak(Box::new(ObjectRoots::<N>::new()));
        (home, Box::leak(Box::new(ObjectSlot::with_roots(index))))
    }

    /// Retain the actual publication to settle the independent pooled root records.
    pub(crate) fn publish_test_owner<const ROOTS: usize>(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<
        (
            Flat,
            FlatIssuer,
            FlatDelete,
            crate::basis::cage::CageOwner,
            &'static crate::basis::cage::ObjectSlot<FlatObject<()>>,
            crate::basis::cage::Published<FlatObject<()>>,
        ),
        Error,
    > {
        use crate::basis::cage::{CageStorage, ObjectRoots, ObjectSlot};
        let home = Box::leak(Box::new(CageStorage::new())).create()?;
        let index = Box::leak(Box::new(ObjectRoots::<ROOTS>::new()));
        let position = &*Box::leak(Box::new(ObjectSlot::with_roots(index)));
        let (flat, issuer, object, delete) =
            self.publish_supervised(home.directory(), position, pages, granule, retirement, mode)?;
        Ok((flat, issuer, delete, home, position, object))
    }
}

#[test]
fn publication_and_retirement_keep_one_instance_and_the_original_receipt() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<4>();
        let slot = Box::leak(Box::new(
            FlatStorage::new(Box::leak(Box::new(SlotStorage::<1>::new()))).unwrap(),
        ));
        let first = Box::leak(Box::new(FlatRetirement::new()));
        let second = Box::leak(Box::new(FlatRetirement::new()));
        let pages = PageCount::new(1);
        let granule = PageSize::new(4096).unwrap();

        // A prepared construction is a candidate, not an issued instance.
        let (home, object) = FlatStorage::recovery_home::<10>();
        let candidate = slot
            .prepare_recoverable(
                home.directory(),
                object,
                pages,
                granule,
                false,
                Box::leak(Box::new(ContentStorage::<1>::new())),
            )
            .ok()
            .unwrap();
        assert!(
            slot.state
                .acquire(|state| state.instance.is_none())
                .unwrap()
        );

        let (original, delete) = slot
            .create_private(pages, granule, first, TurnMode::Fast)
            .unwrap()
            .into_parts();
        assert_eq!(candidate.id(), original.id());
        assert!(matches!(
            slot.create_private(pages, granule, second, TurnMode::Fast),
            Err(Error::Conflict)
        ));
        assert_eq!(original.phase(), Ok(Phase::Living));
        // A spent issuance budget closes only new claims, not this generation.
        original.limit_slot_issues(0);
        assert_eq!(
            slot.state.acquire(|s| s.issued()),
            Ok(Ok(Some(Generation::LAST)))
        );
        assert_eq!(original.phase(), Ok(Phase::Living));
        assert!(matches!(
            delete.maintenance(&original, TurnMode::Fast),
            Err(Error::Scope)
        ));
        assert_eq!(
            original.advance_retirement(delete, TurnMode::Fast),
            Err(Error::Scope)
        );
        assert_eq!(delete.receipt(), Ok(None));
        let (resumed, grant) = first.resume().unwrap().unwrap();
        assert_eq!(resumed.id(), original.id());
        resumed.begin_delete(grant, TurnMode::Fast).unwrap();
        assert_eq!(original.phase(), Ok(Phase::Retiring));
        assert_eq!(slot.state.acquire(|s| s.issued()), Ok(Err(Error::Shut)));
        let (closing, closing_grant) = first.resume().unwrap().unwrap();
        assert_eq!(closing.id(), original.id());
        closing.begin_delete(closing_grant, TurnMode::Fast).unwrap();
        assert!(
            delete
                .maintenance(&original, TurnMode::Fast)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            original.advance_retirement(delete, TurnMode::Fast),
            Ok(RetirementProgress::Retired)
        );
        assert_eq!(original.phase(), Ok(Phase::Retired));
        assert_eq!(slot.state.acquire(|s| s.issued()), Ok(Err(Error::Shut)));
        assert!(first.resume().unwrap().is_none());
        assert!(
            delete
                .maintenance(&original, TurnMode::Fast)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            resumed.begin_delete(grant, TurnMode::Fast),
            Err(Error::Gone)
        );
        let receipt = delete.receipt().unwrap().unwrap();

        // A new instance does not consume the old independent receipt.
        let (next, next_delete) = slot
            .create_private(pages, granule, second, TurnMode::Fast)
            .unwrap()
            .into_parts();
        assert_ne!(next.id(), original.id());
        assert_eq!(
            next.id().generation(),
            Generation::next(Some(original.id().generation())).unwrap()
        );
        assert_eq!(original.phase(), Err(Error::Gone));
        assert_eq!(delete.receipt(), Ok(Some(receipt)));
        assert_eq!(
            original.advance_retirement(delete, TurnMode::Fast),
            Ok(RetirementProgress::Retired)
        );
        assert_eq!(
            next.advance_retirement(delete, TurnMode::Fast),
            Err(Error::Scope)
        );
        assert_eq!(
            next_delete.acknowledge(receipt, TurnMode::Fast),
            Err(Error::Scope)
        );
        delete.acknowledge(receipt, TurnMode::Fast).unwrap();
        assert_eq!(delete.receipt(), Err(Error::Gone));
        assert_eq!(next.phase(), Ok(Phase::Living));
        assert_eq!(slot.state.acquire(|s| s.issued()), Ok(Ok(None)));
        next.begin_delete(next_delete, TurnMode::Fast).unwrap();
        assert_eq!(
            next.advance_retirement(next_delete, TurnMode::Fast),
            Ok(RetirementProgress::Retired)
        );
        next_delete
            .acknowledge(next_delete.receipt().unwrap().unwrap(), TurnMode::Fast)
            .unwrap();
    })
    .join()
    .unwrap();
}

impl FlatIssuer {
    /// Test-only depth construction preserves the exact existing role, including
    /// ordinary Hold and Select paths that have no domain derivation operation.
    pub(crate) fn derive_test_grant(
        &self,
        flat: &Flat,
        source: HoldingAccess<FlatPermit>,
        pool: &'static crate::basis::pend::PendPool<FlatPermit>,
        receiver: &'static crate::basis::pend::HoldingSlot<FlatPermit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<FlatPermit>, crate::basis::pend::BranchRevoker), Error> {
        use crate::basis::pend::{HOLDING_PINS, HOLDING_TURNS};
        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan(&mut plan)?;
        pool.plan_publication(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = flat.locked(held)?;
            state.admit_ordinary()?;
            let permit = source.resolve(held)?;
            if self.original() != flat.id || permit.flat != flat.id {
                return Err(Error::Scope);
            }
            let proof = crate::basis::pend::Derivation::fixture(held, source, permit, |_, _| {});
            Ok(proof.commit(pool, receiver)?)
        })?
    }
}

#[test]
fn final_flat_instance_retires_even_when_no_successor_can_publish() {
    std::thread::spawn(|| {
        crate::utils::sync::local::supply::<4>();
        let slot = Box::leak(Box::new(
            FlatStorage::new(Box::leak(Box::new(SlotStorage::<1>::new()))).unwrap(),
        ));
        let original_return = Box::leak(Box::new(FlatRetirement::new()));
        let final_return = Box::leak(Box::new(FlatRetirement::new()));
        let unused_return = Box::leak(Box::new(FlatRetirement::new()));
        let pages = PageCount::new(1);
        let granule = PageSize::new(4096).unwrap();

        let (first, first_delete) = slot
            .create_private(pages, granule, original_return, TurnMode::Fast)
            .unwrap()
            .into_parts();
        first.begin_delete(first_delete, TurnMode::Fast).unwrap();
        assert_eq!(
            first.advance_retirement(first_delete, TurnMode::Fast),
            Ok(RetirementProgress::Retired)
        );
        let original_receipt = first_delete.receipt().unwrap().unwrap();

        // Seed a fully retired predecessor without billions of publications.
        slot.state
            .acquire(|state| {
                let predecessor = FlatId::at(
                    slot,
                    Generation::try_from(
                        core::num::NonZeroU64::new(u64::from(u32::MAX) - 1).unwrap(),
                    )
                    .unwrap(),
                );
                state.slots.advance_empty_scope(Some(predecessor)).unwrap();
            })
            .unwrap();

        let (final_flat, final_delete) = slot
            .create_private(pages, granule, final_return, TurnMode::Fast)
            .unwrap()
            .into_parts();
        assert!(core::ptr::eq(
            final_flat.id().storage(),
            first.id().storage()
        ));
        assert_eq!(final_flat.id().generation(), Generation::LAST);
        assert_eq!(first.phase(), Err(Error::Gone));
        final_flat
            .begin_delete(final_delete, TurnMode::Fast)
            .unwrap();
        assert_eq!(
            final_flat.advance_retirement(final_delete, TurnMode::Fast),
            Ok(RetirementProgress::Retired)
        );
        assert!(matches!(
            slot.create_private(pages, granule, unused_return, TurnMode::Fast),
            Err(Error::Exhausted)
        ));
        assert_eq!(first_delete.receipt(), Ok(Some(original_receipt)));
        first_delete
            .acknowledge(original_receipt, TurnMode::Fast)
            .unwrap();
        final_delete
            .acknowledge(final_delete.receipt().unwrap().unwrap(), TurnMode::Fast)
            .unwrap();
    })
    .join()
    .unwrap();
}

impl Flat {
    /// Exercise the actual commit boundary without billions of placements.
    pub(crate) fn limit_slot_issues(&self, remaining: u32) {
        self.id
            .storage()
            .state
            .acquire(|state| {
                state.check_instance(self.id).unwrap();
                let instance = state.instance_mut().unwrap();
                let last = core::num::NonZeroU64::new(u64::from(u32::MAX - remaining)).unwrap();
                let issued = Generation::try_from(last).unwrap();
                let budget = instance.issuance.ready_mut().unwrap();
                assert!(*budget < Some(issued));
                *budget = Some(issued);
            })
            .unwrap();
    }
}

impl super::SlotPlan {
    pub(crate) fn recheck(self) -> Result<crate::basis::cell::CellId, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| self.cell(held).map(|cell| cell.id()))?
    }
}
