//! Real closed Candidate publication and exact Recoverable disposition exits.

use crate::basis::flat::FlatTurn;
use limen_treaty::model::{PageOffset, PageRange};

use crate::basis::flat::data::{RecoveryHolding, RecoveryPermit, RecoveryReference, RecoveryRole};
use crate::basis::flat::{
    CareControl, CareRequest, CareRequestId, Error, Flat, HeldAt, SlotInsertion, TurnAccess,
    TurnMode, TurnWorkspace, care::request::Duty,
};
use crate::{
    basis::{
        cage::{
            Directory, ObjectSlot, Published,
            consent::{RECEIPT_PINS, RECEIPT_TURNS},
        },
        cell::{CareId, Cell, CellObject, CellReturn, CellStorage, InitializedCell},
        pend::initial::Handle,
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
            plan.insert(&self.slot.state).expect("original Flat");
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
                    current.reference().physical(),
                )?;
                let candidate =
                    self.commit_candidate(held, placement, cell, round, ticket, current);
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
            || material.physical().length().get() != self.granule.get()
            || !material
                .physical()
                .start()
                .get()
                .is_multiple_of(self.granule.get())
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
    ) -> Result<(SlotInsertion<'turn>, CareControl, CareRequestId), Error> {
        self.check_recovery_role_locked(held, hold, RecoveryRole::CandidateHold, range)?;
        self.check_recovery_role_locked(
            held,
            content,
            RecoveryRole::ContentAuthority { discard: false },
            range,
        )?;
        let issue =
            self.check_recovery_role_locked(held, current, RecoveryRole::CurrentMaintain, range)?;
        withdrawal.validate_permit(
            held,
            issue,
            self.id,
            RecoveryPermit::for_settlement_release(self.id, self.recovery_extent()),
        )?;
        let turn = FlatTurn::new(held);
        let state = self.locked(held)?;
        state.recovery_return()?;
        let placement = state.prepare_interval(turn, range)?;
        let current = CareControl::recovery(held, self.id, *current, issue)?;
        let ticket = request.preflight(held)?;
        Ok((placement, current, ticket))
    }

    fn commit_candidate<'turn>(
        &self,
        held: &mut TurnAccess<'turn>,
        placement: SlotInsertion<'turn>,
        cell: Cell,
        round: CareId,
        ticket: CareRequestId,
        current: CareControl,
    ) -> (HeldAt, CareId, CareRequestId) {
        let turn = FlatTurn::new(held);
        let at = placement.at();
        let id = cell.id();
        let state = self.locked(held).expect("preflighted original Flat");
        let published = state.publish_candidate(turn, placement, cell, ticket);
        assert_eq!(published, at);
        ticket.start_independent(held, at, id, round, Duty::Candidate(current.reference()));
        (at, round, ticket)
    }
}
