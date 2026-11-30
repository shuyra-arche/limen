//! The resident DELETE owner and bounded retirement of an exact Flat.

use limen_treaty::model::{PageCount, PageOffset, PageRange, PageSize};

use super::{
    AccessCursor, CellId, CellRef, CellReturn, DirectSlot, Error, Flat, FlatId, FlatPermit,
    FlatRight, FlatSlot, HeldAt, Holding, HoldingAccess, Key, MaintenanceId, MaintenancePhase,
    MaintenanceReceiver, Phase, State, TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    cell,
    content::{ContentBoundary, ContentDisposition},
    recoverable::{
        DELETE_POSITION, Disposition, RecoveryConsent, RecoveryHolding, RecoveryOffer,
        RecoveryPermit, RecoveryReceiver, RecoveryRole,
    },
};
use crate::{basis::pend::first_issue, metal::memory::allocator::treaty::Retired};

#[derive(Clone, Copy)]
struct Binding {
    id: FlatId,
    pages: PageCount,
    granule: PageSize,
    slot: &'static FlatSlot,
}

impl Binding {
    fn new(flat: &Flat) -> Self {
        Self {
            id: flat.id,
            pages: flat.pages,
            granule: flat.granule,
            slot: flat.slot,
        }
    }

    fn flat(self) -> Flat {
        Flat {
            id: self.id,
            pages: self.pages,
            granule: self.granule,
            slot: self.slot,
        }
    }
}

#[derive(Clone, Copy)]
enum Record {
    Vacant,
    Ready {
        binding: Binding,
        holding: DeleteHolding,
    },
    Shutting(Binding),
    Retired(DeleteReceipt),
}

#[derive(Clone, Copy)]
enum DeleteHolding {
    Ordinary(HoldingAccess<FlatPermit>),
    Recoverable(RecoveryHolding),
}

impl Record {
    fn belongs_to(self, flat: FlatId) -> bool {
        match self {
            Self::Vacant => false,
            Self::Ready { binding, .. } | Self::Shutting(binding) => binding.id == flat,
            Self::Retired(receipt) => receipt.flat == flat,
        }
    }
}

/// A prepaid independent DELETE position for a trusted Flat constructor.
/// Its dedicated Cell receiver supplies one outstanding handoff at a time.
pub struct FlatRetirement {
    root: DirectSlot<FlatPermit>,
    recoverable: RecoveryReceiver,
    record: TurnLock<Record>,
    returning: CellReturn,
}

impl FlatRetirement {
    pub const fn new() -> Self {
        Self {
            root: DirectSlot::new(),
            recoverable: RecoveryReceiver::new(),
            record: TurnLock::new(Record::Vacant),
            returning: CellReturn::new(),
        }
    }

    pub(super) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.root.plan(plan);
        plan.insert(&self.record)
            .expect("original Flat retirement position");
    }

    pub(super) fn preflight_publication(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if !matches!(
            held.access(&self.record)
                .expect("original Flat retirement position"),
            Record::Vacant
        ) {
            return Err(Error::Conflict);
        }
        self.root.check_publication(held)?;
        Ok(())
    }

    pub(super) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        range: PageRange,
    ) -> FlatDelete {
        let permit = FlatPermit {
            flat: flat.id,
            range,
            right: FlatRight::Delete,
        };
        let (holding, _) = self
            .root
            .publish(held, permit)
            .expect("preflighted Flat DELETE root");
        *held
            .access(&self.record)
            .expect("original Flat retirement position") = Record::Ready {
            binding: Binding::new(flat),
            holding: DeleteHolding::Ordinary(holding),
        };
        FlatDelete {
            owner: self,
            flat: flat.id,
        }
    }

    /// Claim the resident original DELETE receiver through its real owner.
    /// The role cannot be released by a caller before DELETE acceptance.
    pub fn claim_recoverable(&'static self) -> Result<RecoveryDeleteReceiver, Error> {
        Ok(RecoveryDeleteReceiver(self.recoverable.claim()?))
    }

    pub(super) fn plan_recovery(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.record)
            .expect("original Flat retirement position");
    }

    pub(super) fn preflight_recovery(
        &'static self,
        held: &mut TurnAccess<'_>,
        delete: &RecoveryConsent,
    ) -> Result<(), Error> {
        if !self.recoverable.matches_consent(delete) {
            return Err(Error::Scope);
        }
        if !matches!(
            held.access(&self.record)
                .expect("original Flat retirement position"),
            Record::Vacant
        ) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(super) fn publish_recovery(
        &'static self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        delete: RecoveryConsent,
    ) -> FlatDelete {
        let holding = self
            .recoverable
            .installed(held, delete)
            .expect("jointly published DELETE");
        *held
            .access(&self.record)
            .expect("original Flat retirement position") = Record::Ready {
            binding: Binding::new(flat),
            holding: DeleteHolding::Recoverable(holding),
        };
        FlatDelete {
            owner: self,
            flat: flat.id,
        }
    }

    pub(super) fn recovery_returns(&self) -> &CellReturn {
        &self.returning
    }

    /// Reacquire the exact original closure work without the initiating
    /// binding. This position is held by the trusted, independent owner.
    pub fn resume(&'static self) -> Result<Option<(Flat, FlatDelete)>, Error> {
        let binding = self.record.acquire(|record| match *record {
            Record::Ready { binding, .. } | Record::Shutting(binding) => Some(binding),
            _ => None,
        })?;
        Ok(binding.map(|binding| {
            (
                binding.flat(),
                FlatDelete {
                    owner: self,
                    flat: binding.id,
                },
            )
        }))
    }
}

/// The real resident DELETE recipient's consent-only side. The publication
/// installs its operative holding into the retirement owner itself.
pub struct RecoveryDeleteReceiver(first_issue::Receiver<FlatId, RecoveryPermit>);

impl RecoveryDeleteReceiver {
    pub fn consent(
        &self,
        offer: RecoveryOffer,
        flat: FlatId,
        permit: RecoveryPermit,
        mode: TurnMode,
    ) -> Result<RecoveryConsent, Error> {
        if permit.role() != RecoveryRole::Delete {
            return Err(Error::Scope);
        }
        Ok(self.0.consent(offer, DELETE_POSITION, flat, permit, mode)?)
    }

    pub fn withdraw(&self, consent: RecoveryConsent) -> Result<(), Error> {
        Ok(self.0.withdraw(consent)?)
    }
}

impl Default for FlatRetirement {
    fn default() -> Self {
        Self::new()
    }
}

/// The exact original independent DELETE holding. Acceptance consumes its
/// live root once and leaves the original resident advancement record.
#[derive(Clone, Copy)]
pub struct FlatDelete {
    owner: &'static FlatRetirement,
    flat: FlatId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeleteReceipt {
    flat: FlatId,
}

impl DeleteReceipt {
    pub fn flat(self) -> FlatId {
        self.flat
    }
}

impl FlatDelete {
    pub(super) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.owner.record)
            .expect("original Flat retirement record");
    }

    fn record<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Record, Error> {
        let record = held
            .access(&self.owner.record)
            .expect("original Flat retirement record");
        if !record.belongs_to(self.flat) {
            return Err(Error::Gone);
        }
        Ok(record)
    }

    pub(super) fn check_accepted(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
    ) -> Result<(), Error> {
        if self.flat != flat || !matches!(*self.record(held)?, Record::Shutting(_)) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(super) fn check_recovery_withdrawal(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
        owner: &FlatRetirement,
    ) -> Result<(), Error> {
        if self.flat != flat || !core::ptr::eq(self.owner, owner) {
            return Err(Error::Scope);
        }
        match *self.record(held)? {
            Record::Ready {
                holding: DeleteHolding::Recoverable(_),
                ..
            }
            | Record::Shutting(_) => Ok(()),
            _ => Err(Error::Scope),
        }
    }

    /// A bound view of the dedicated return position. It exposes no ability
    /// to insert a disposition or to operate on a later Flat generation.
    pub fn receiver(self) -> FlatReturn {
        FlatReturn(self)
    }

    /// Read the original terminal decision even after a different
    /// retirement owner receives a new Flat in the same instance slot.
    pub fn receipt(self) -> Result<Option<DeleteReceipt>, Error> {
        self.owner.record.acquire(|record| {
            if !record.belongs_to(self.flat) {
                return Err(Error::Gone);
            }
            Ok(match *record {
                Record::Retired(receipt) => Some(receipt),
                _ => None,
            })
        })?
    }

    /// End retention of the original terminal record after the return
    /// owner has handed off its last Cell to original source retirement.
    pub fn acknowledge(self, receipt: DeleteReceipt, mode: TurnMode) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan);
        self.owner.returning.plan(&mut plan);
        plan.acquire(mode, |held| {
            if !matches!(*self.record(held)?, Record::Retired(original) if original == receipt) {
                return Err(Error::Scope);
            }
            self.owner.returning.check_empty(held)?;
            *self.record(held)? = Record::Vacant;
            Ok(())
        })?
    }
}

/// The original DELETE's controlled view of its one Cell return position.
#[derive(Clone, Copy)]
pub struct FlatReturn(FlatDelete);

impl FlatReturn {
    pub fn observe(self) -> Result<Option<CellId>, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        self.0.plan(&mut plan);
        let returning = &self.0.owner.returning;
        returning.plan(&mut plan);
        plan.acquire(TurnMode::Fast, |held| {
            self.0.record(held)?;
            Ok(returning.observe_locked(held))
        })?
    }

    pub fn closed_accesses(self, id: CellId) -> Result<AccessCursor, Error> {
        if self.observe()? != Some(id) {
            return Err(Error::Scope);
        }
        // The exact CellId is never reused, even if the return slot is
        // settled concurrently before acquiring its Cell discovery cursor.
        Ok(self.0.owner.returning.closed_accesses(id)?)
    }

    /// Transfer the original physical return token after accesses settle.
    /// Source accounting is the separate owner's obligation thereafter.
    ///
    /// # Safety
    /// Preserve the original working mapping through this transfer.
    pub unsafe fn retire(
        self,
        id: CellId,
        receiver: &mut Option<Retired>,
        mode: TurnMode,
    ) -> Result<(), cell::Error> {
        let returning = &self.0.owner.returning;
        let slot = returning.slot(id)?;
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        self.0.plan(&mut plan);
        returning.plan(&mut plan);
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            self.0.record(held).map_err(|_| cell::Error::Scope)?;
            unsafe { returning.retire_locked(held, slot, id, receiver) }
        })?
    }
}

struct Candidate {
    at: HeldAt,
    range: PageRange,
    next: PageOffset,
    cell: CellRef,
    recoverable: bool,
}

/// Maintenance still owed by the Holding at the accepted DELETE cursor.
/// Observing an accepted receiver does not prove its effect has completed.
pub struct RetirementMaintenance {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub phase: MaintenancePhase,
    pub receiver: Option<MaintenanceReceiver>,
}

impl State {
    fn retirement_holding(&self) -> Option<(Key<FlatId>, &Holding)> {
        let slot = self.tree.lower_bound(|slot| {
            let (_, holding) = self
                .entries
                .published_at(slot.index())
                .expect("indexed Holding");
            self.next_retirement.cmp(&holding.range.start())
        })?;
        Some(
            self.entries
                .published_at(slot.index())
                .expect("indexed Holding"),
        )
    }

    pub(super) fn check_retirement_cursor(&self, expected: HeldAt) -> Result<PageRange, Error> {
        if self.phase != Phase::Shutting {
            return Err(Error::Scope);
        }
        let (key, holding) = self.retirement_holding().ok_or(Error::Gone)?;
        if self.held_at(key, holding) != expected {
            return Err(Error::Scope);
        }
        Ok(holding.range)
    }
}

impl Flat {
    /// Rediscover maintenance from the accepted DELETE record without a
    /// caller's request, controller or saved copy of either Holding.
    pub fn retirement_maintenance(
        &self,
        delete: FlatDelete,
        mode: TurnMode,
    ) -> Result<Option<RetirementMaintenance>, Error> {
        if delete.flat != self.id {
            return Err(Error::Scope);
        }
        let expected = self.slot.state.acquire(|state| {
            state.check_instance(self.id)?;
            Ok::<_, Error>(
                state
                    .retirement_holding()
                    .map(|(key, holding)| state.held_at(key, holding)),
            )
        })??;
        let Some(expected) = expected else {
            return delete.owner.record.acquire(|record| match *record {
                Record::Shutting(binding) if binding.id == self.id => Ok(None),
                Record::Retired(receipt) if receipt.flat == self.id => Ok(None),
                _ => Err(Error::Scope),
            })?;
        };
        self.with_holding_plan::<3, _>(
            expected,
            mode,
            |plan| {
                delete.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.check_accepted(held, self.id)?;
                self.locked(held)?.check_retirement_cursor(expected)?;
                let binding = self.locked(held)?.original(expected)?.maintenance;
                let Some((round, phase)) = cell.current_maintenance(held)? else {
                    return if binding.is_none() {
                        Ok(None)
                    } else {
                        Err(Error::Conflict)
                    };
                };
                let receiver = binding.ok_or(Error::Conflict)?.receiver;
                if let MaintenancePhase::Accessing { access } = phase {
                    cell.check_maintenance_receiver(
                        held,
                        round,
                        access,
                        receiver.ok_or(Error::Conflict)?.id(),
                    )?;
                } else if receiver.is_some() {
                    return Err(Error::Conflict);
                }
                Ok(Some(RetirementMaintenance {
                    held: expected,
                    round,
                    phase,
                    receiver,
                }))
            },
        )
    }

    /// Accept DELETE under the resident, full-range original holding.
    /// The accepted record is sufficient to resume once that root ends.
    pub fn begin_delete(&self, delete: FlatDelete, mode: TurnMode) -> Result<(), Error> {
        if delete.flat != self.id {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<3>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        delete.plan(&mut plan);
        let original = delete.owner.record.acquire(|record| {
            if !record.belongs_to(delete.flat) {
                return Err(Error::Gone);
            }
            match *record {
                Record::Ready { holding, .. } => Ok(Some(holding)),
                Record::Shutting(_) => Ok(None),
                _ => Err(Error::Gone),
            }
        })??;
        match original {
            Some(DeleteHolding::Ordinary(holding)) => holding.plan(&mut plan)?,
            Some(DeleteHolding::Recoverable(holding)) => holding.plan(&mut plan)?,
            None => {}
        }
        plan.acquire(mode, |held| {
            let (binding, holding) = match *delete.record(held)? {
                Record::Ready { binding, holding } => (binding, holding),
                Record::Shutting(_) => return Ok(()),
                Record::Retired(_) => return Err(Error::Gone),
                Record::Vacant => unreachable!("validated retirement record"),
            };
            self.locked(held)?.check_open()?;
            let full = PageOffset::new(0)
                .range(self.pages)
                .expect("nonempty Flat extent");
            match holding {
                DeleteHolding::Ordinary(holding) => {
                    self.locked(held)?.check_ordinary()?;
                    let permit = holding.resolve(held)?;
                    if permit.flat != self.id
                        || permit.range != full
                        || permit.right != FlatRight::Delete
                    {
                        return Err(Error::Scope);
                    }
                    holding.release_locked(held)?;
                }
                DeleteHolding::Recoverable(holding) => {
                    self.check_recovery_role_locked(held, &holding, RecoveryRole::Delete, full)?;
                    holding.release_and_acknowledge_locked(held)?;
                }
            }
            let state = self.locked(held).expect("preflighted original Flat");
            state.next_retirement = PageOffset::new(0);
            state.phase = Phase::Shutting;
            *delete.record(held).expect("preflighted retirement record") =
                Record::Shutting(binding);
            Ok(())
        })?
    }

    /// Attempt one original handoff. Busy, a changed candidate, or an
    /// unsettled maintenance round leaves the current cursor unchanged.
    /// An empty index ends the Flat while its source refunds may continue.
    pub fn advance_retirement(
        &self,
        delete: FlatDelete,
        mode: TurnMode,
    ) -> Result<Option<CellId>, Error> {
        if delete.flat != self.id {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        delete.plan(&mut plan);
        let next = plan.acquire(mode, |held| {
            match *delete.record(held)? {
                Record::Shutting(_) => {}
                Record::Retired(_) => return Ok(None),
                _ => return Err(Error::Scope),
            }
            let state = self.locked(held)?;
            if state.phase != Phase::Shutting {
                return Err(Error::Scope);
            }
            let next = state.next_retirement;
            let Some((key, holding)) = state.retirement_holding() else {
                assert!(
                    state.tree.is_empty(),
                    "nothing can be inserted behind the closure cursor"
                );
                if matches!(&state.disposition, Disposition::Recoverable { content, .. } if !content.is_empty()) {
                    return Err(Error::Conflict);
                }
                state.phase = Phase::Retired;
                let receipt = DeleteReceipt { flat: self.id };
                *delete.record(held).expect("preflighted retirement record") =
                    Record::Retired(receipt);
                return Ok(None);
            };
            let recoverable = state.check_ordinary().is_err();
            if recoverable && holding.content.as_ref().map(|content| content.disposition()) != Some(ContentDisposition::Candidate) {
                // A Resident waits here for its exact approved Preserve or
                // Discard. DELETE alone does not surrender content.
                return Err(Error::Conflict);
            }
            Ok(Some(Candidate {
                at: state.held_at(key, holding),
                range: holding.range,
                next,
                cell: holding.cell.reference(),
                recoverable,
            }))
        })??;
        let Some(candidate) = next else {
            return Ok(None);
        };

        let maintenance = self.with_holding(candidate.at, mode, |held, cell| {
            let binding = self.locked(held)?.original(candidate.at)?.maintenance;
            match (binding, cell.current_maintenance(held)?) {
                (None, None) => Ok(None),
                (Some(binding), Some((round, super::MaintenancePhase::Quiescent { after }))) => {
                    Ok(Some((binding.request, round, after)))
                }
                (Some(_), Some(_)) => Err(crate::basis::cell::Error::Access.into()),
                _ => Err(Error::Conflict),
            }
        })?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        candidate.cell.slot().plan(&mut plan);
        delete.plan(&mut plan);
        let returning = &delete.owner.returning;
        returning.plan(&mut plan);
        if let Some((ticket, _, _)) = maintenance {
            ticket.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            if !matches!(*delete.record(held)?, Record::Shutting(_)) {
                return Err(Error::Gone);
            }
            let state = self.locked(held)?;
            if state.phase != Phase::Shutting || state.next_retirement != candidate.next {
                return Err(Error::Gone);
            }
            let original = state.original(candidate.at)?;
            if original.cell.id() != candidate.cell.id() || original.range != candidate.range {
                return Err(Error::Gone);
            }
            let content = if candidate.recoverable {
                let (_, maintenance, after) = maintenance.ok_or(Error::Conflict)?;
                if !core::ptr::eq(state.recovery_return()?, delete.owner) {
                    return Err(Error::Scope);
                }
                let boundary = ContentBoundary {
                    held: candidate.at,
                    maintenance,
                    after,
                };
                let (index, content) = state.content_and_holding(candidate.at)?;
                if content.disposition() != ContentDisposition::Candidate {
                    return Err(Error::Conflict);
                }
                Some((boundary, index.plan_cancel(content, boundary)?))
            } else {
                state.check_ordinary()?;
                None
            };
            returning.check_empty(held)?;
            if let Some((ticket, round, after)) = maintenance {
                self.finish_maintenance_held(
                    held,
                    candidate.at,
                    candidate.cell,
                    round,
                    after,
                    ticket,
                    None,
                    super::MaintenanceResult::Released,
                )?;
            } else {
                candidate.cell.check_open(held)?;
            }
            if let Some((boundary, cancellation)) = content {
                self.publish_content_access_locked(held, boundary, cancellation);
            }
            let state = self.locked(held).expect("original Flat still protected");
            let disposition = state.remove(candidate.at);
            state.next_retirement = candidate.range.end();
            if maintenance.is_none() {
                disposition
                    .shut_disposition(held)
                    .expect("preflighted open Cell");
            }
            let id = disposition.id();
            returning.receive(held, disposition);
            Ok(Some(id))
        })?
    }
}
