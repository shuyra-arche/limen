//! Real closed Candidate publication and exact Recoverable disposition exits.

use crate::basis::hold::TurnScope;
use limen_treaty::model::{PageOffset, PageRange};

use crate::basis::hold::data::{RecoveryHolding, RecoveryReference, RecoveryRole};
use crate::basis::hold::{
    CareRequest, CareRequestId, Error, Flat, HeldAt, SlotInsertion, TurnAccess, TurnMode,
    TurnWorkspace,
};
use crate::{
    basis::{
        cage::{
            Directory, ObjectSlot, Published,
            consent::{RECEIPT_PINS, RECEIPT_TURNS},
        },
        care::CareId,
        material::{CellObject, CellReturn, CellStorage, Disposition, InitializedCell},
        pend::{HoldingIdentity, initial::Handle},
    },
    utils::allocator::treaty::MappedStorage,
};

impl Flat {
    /// Construct a closed Candidate directly in its original shared
    /// publication. The Flat takes the unique disposition; the Cage retains
    /// its actual placed custody and independently funded return.
    pub fn create_shared_candidate(
        &self,
        page: PageOffset,
        home: Directory<'_>,
        object: &'static ObjectSlot<CellObject>,
        returning: &'static CellReturn,
        slot: &'static CellStorage,
        spending: Handle,
        material: MappedStorage<'static>,
        hold: &RecoveryHolding,
        content: &RecoveryHolding,
        current: &RecoveryHolding,
        withdrawal: RecoveryReference,
        request: &'static CareRequest,
        mode: TurnMode,
    ) -> Result<
        (Published<CellObject>, (HeldAt, CareId, CareRequestId)),
        (MappedStorage<'static>, Error),
    > {
        let range = match self.candidate_range(page, &material) {
            Ok(range) => range,
            Err(error) => return Err((material, error)),
        };
        let mut cleared = Some(InitializedCell::cleared(material));
        let result = (|| -> Result<_, Error> {
            let mut workspace = TurnWorkspace::<{ 10 + 4 * RECEIPT_TURNS }>::new();
            let mut pins = [const { None }; 4 * RECEIPT_PINS];
            let mut plan = workspace.plan_with_pins(&mut pins);
            self.id.storage().plan(&mut plan);
            spending.plan_initial_access(&mut plan)?;
            slot.plan(&mut plan);
            object.plan_publication(home, &mut plan);
            returning.plan(&mut plan);
            hold.plan(&mut plan)?;
            content.plan(&mut plan)?;
            current.plan(&mut plan)?;
            withdrawal.plan(&mut plan)?;
            request.plan(&mut plan);
            plan.acquire(mode, |held| {
                let (placement, current, ticket) = self.preflight_candidate(
                    held, range, hold, content, current, withdrawal, request,
                )?;
                let (published, (cell, round)) = slot.publish_shared_candidate(
                    held,
                    spending,
                    &mut cleared,
                    home,
                    object,
                    returning,
                    current,
                )?;
                let candidate = self.commit_candidate(held, placement, cell, round, ticket);
                Ok((published, candidate))
            })?
        })();
        result.map_err(|error| {
            (
                cleared
                    .expect("failed preflight retains original bytes")
                    .into_material(),
                error,
            )
        })
    }

    fn candidate_range(
        &self,
        page: PageOffset,
        material: &MappedStorage<'static>,
    ) -> Result<PageRange, Error> {
        let range = page
            .range(limen_treaty::model::PageCount::new(1))
            .ok_or(Error::Scope)?;
        if !self.recovery_extent().covers(range)
            || material.physical().length().get() != self.layout.granule.get()
            || !material
                .physical()
                .start()
                .get()
                .is_multiple_of(self.layout.granule.get())
        {
            return Err(Error::Scope);
        }
        Ok(range)
    }

    fn preflight_candidate<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        range: PageRange,
        hold: &RecoveryHolding,
        content: &RecoveryHolding,
        current: &RecoveryHolding,
        withdrawal: RecoveryReference,
        request: &'static CareRequest,
    ) -> Result<(SlotInsertion<'turn>, HoldingIdentity, CareRequestId), Error> {
        self.check_recovery_role_locked(held, hold, RecoveryRole::CandidateHold, range)?;
        self.check_recovery_role_locked(
            held,
            content,
            RecoveryRole::ContentAuthority { discard: false },
            range,
        )?;
        let issue =
            self.check_recovery_role_locked(held, current, RecoveryRole::CurrentMaintain, range)?;
        self.check_recovery_reference_locked(
            held,
            &withdrawal,
            RecoveryRole::SettlementRelease,
            range,
        )?;
        let turn = TurnScope::new(held);
        let state = self.locked(held)?;
        state.check_open()?;
        let placement = state.prepare_slot(turn, range)?;
        let current = current.holding_identity(held, issue, self.id)?;
        let ticket = request.preflight(held)?;
        Ok((placement, current, ticket))
    }

    fn commit_candidate<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        placement: SlotInsertion<'turn>,
        cell: Disposition,
        round: CareId,
        ticket: CareRequestId,
    ) -> (HeldAt, CareId, CareRequestId) {
        let turn = TurnScope::new(held);
        let state = self.locked(held).expect("preflighted original Flat");
        let at = state.publish_candidate(turn, placement, cell, ticket);
        ticket.start_independent(held, round);
        (at, round, ticket)
    }
}
