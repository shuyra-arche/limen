use super::*;
use std::boxed::Box;

impl FlatSlot {
    pub(crate) fn recovery_home<const N: usize>() -> (
        crate::basis::cage::CageOwner,
        &'static crate::basis::cage::ObjectSlot<crate::basis::flat::RecoverableObject>,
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

    /// Physical test supply for an ordinary Flat with an independently appointed DELETE position.
    pub(crate) fn publish_test_flat<const ROOTS: usize>(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<(Flat, FlatIssuer, FlatDelete), Error> {
        use crate::basis::cage::{CageStorage, ObjectRoots, ObjectSlot};
        let home = Box::leak(Box::new(CageStorage::new())).create()?;
        let index = Box::leak(Box::new(ObjectRoots::<ROOTS>::new()));
        let position = Box::leak(Box::new(ObjectSlot::with_roots(index)));
        self.publish_supervised(home.directory(), position, pages, granule, retirement, mode)
            .map(|(flat, issuer, _, delete)| (flat, issuer, delete))
    }
}

#[test]
fn publication_and_retirement_keep_one_instance_and_the_original_receipt() {
    std::thread::spawn(|| {
        crate::metal::processor::executor::local::supply::<4>();
        let slot = Box::leak(Box::new(
            FlatSlot::new(Box::leak(Box::new(HoldingStorage::<1>::new()))).unwrap(),
        ));
        let first = Box::leak(Box::new(FlatRetirement::new()));
        let second = Box::leak(Box::new(FlatRetirement::new()));
        let pages = PageCount::new(1);
        let granule = PageSize::new(4096).unwrap();

        // A prepared construction is a candidate, not an issued instance.
        let (home, object) = FlatSlot::recovery_home::<10>();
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
        assert_eq!(original.phase(), Ok(Phase::Open));
        original.begin_delete(delete, TurnMode::Fast).unwrap();
        assert_eq!(original.phase(), Ok(Phase::Shutting));
        assert_eq!(
            original.advance_retirement(delete, TurnMode::Fast),
            Ok(RetirementProgress::Retired)
        );
        assert_eq!(original.phase(), Ok(Phase::Retired));
        let receipt = delete.receipt().unwrap().unwrap();

        // A new instance does not consume the old independent receipt.
        let (next, next_delete) = slot
            .create_private(pages, granule, second, TurnMode::Fast)
            .unwrap()
            .into_parts();
        assert_ne!(next.id(), original.id());
        assert_eq!(
            next.id().generation,
            Generation::next(Some(original.id().generation)).unwrap()
        );
        assert_eq!(original.phase(), Err(Error::Gone));
        assert_eq!(delete.receipt(), Ok(Some(receipt)));
        delete.acknowledge(receipt, TurnMode::Fast).unwrap();
        assert_eq!(next.phase(), Ok(Phase::Open));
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
        use crate::basis::pend::{DerivationSupply, HOLDING_PINS, HOLDING_TURNS};
        let supply = DerivationSupply::Pool(pool);
        let mut work = TurnWorkspace::<{ HOLDING_TURNS + 3 }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan_maintenance_delivery(flat, &mut plan);
        source.plan(&mut plan)?;
        supply.plan(&mut plan);
        receiver.plan(&mut plan);
        plan.acquire(mode, |held| {
            let state = flat.locked(held)?;
            state.check_open()?;
            state.check_ordinary()?;
            let permit = source.resolve(held)?;
            if self.flat != flat.id || permit.flat != flat.id {
                return Err(Error::Scope);
            }
            let receiver = receiver.prepare(held)?;
            Ok(supply.derive(source, held, receiver, permit)?)
        })?
    }
}
