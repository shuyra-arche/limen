//! Progress the accepted DELETE under the original Flat protection.

use limen_treaty::model::{PageOffset, PageRange};

use super::{
    Error, Flat, FlatRight, HeldAt, Holding, MaintenanceReceiver, RecoveryRole, State, TurnMode,
    TurnWorkspace,
    content::{ContentBoundary, ContentDisposition},
    holding::reference::{HoldingPlan, HoldingRef},
};
use crate::basis::cell::{CellId, MaintenanceId, MaintenancePhase};

mod record;
mod returning;
use record::{DeleteHolding, Record};
pub use record::{DeleteReceipt, FlatDelete, FlatRetirement, RecoveryDeleteReceiver};
pub use returning::FlatReturn;

struct Candidate {
    range: PageRange,
    next: PageOffset,
    holding: HoldingPlan,
    recoverable: bool,
}

/// Maintenance still owed by the Holding at the accepted DELETE cursor.
/// Observing an accepted receiver does not prove its effect has completed.
pub struct RetirementMaintenance {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub request: super::MaintenanceRequestId,
    pub phase: MaintenancePhase,
    pub receiver: Option<MaintenanceReceiver>,
}

impl State {
    fn retirement_cursor(&self) -> Option<PageOffset> {
        match self.instance.as_ref()?.lifecycle {
            super::Lifecycle::Shutting(next) => Some(next),
            _ => None,
        }
    }

    fn begin_retirement(&mut self) {
        let instance = self.instance_mut().expect("preflighted Flat");
        assert!(instance.lifecycle == super::Lifecycle::Open);
        instance.lifecycle = super::Lifecycle::Shutting(PageOffset::new(0));
    }

    fn finish_retirement(&mut self) -> Result<(), Error> {
        if self.retirement_cursor().is_none() {
            return Err(Error::Scope);
        }
        assert!(self.holdings.is_empty());
        if let super::Contract::Recoverable(contract) = &self.instance()?.contract
            && (!contract.content.is_empty() || contract.span.is_some())
        {
            return Err(Error::Conflict);
        }
        self.instance_mut()?.lifecycle = super::Lifecycle::Retired;
        Ok(())
    }

    pub(in crate::basis::flat) fn settle_retirement_holding(
        &mut self,
        expected: HeldAt,
        range: PageRange,
    ) -> crate::basis::cell::Cell {
        assert_eq!(
            self.check_retirement_cursor(expected),
            Ok(range),
            "original retirement handoff"
        );
        let cell = self.remove(expected);
        self.instance_mut().expect("original Flat").lifecycle =
            super::Lifecycle::Shutting(range.end());
        cell
    }

    fn retirement_holding(&self) -> Option<(HeldAt, &Holding)> {
        self.holdings.lower_bound(self.retirement_cursor()?)
    }

    pub(super) fn check_retirement_cursor(&self, expected: HeldAt) -> Result<PageRange, Error> {
        if self.retirement_cursor().is_none() {
            return Err(Error::Scope);
        }
        let (at, holding) = self.retirement_holding().ok_or(Error::Gone)?;
        if at != expected {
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
            Ok::<_, Error>(state.retirement_holding().map(|(at, _)| at))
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
                let binding = binding.ok_or(Error::Conflict)?;
                let receiver = binding.receiver();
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
                    request: binding.request(),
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
                Record::Held { holding, .. } => Ok(Some(holding)),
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
                Record::Held { binding, holding } => (binding, holding),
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
            state.begin_retirement();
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
            let next = state.retirement_cursor().ok_or(Error::Scope)?;
            let Some((at, holding)) = state.retirement_holding() else {
                state.finish_retirement()?;
                let receipt = DeleteReceipt { flat: self.id };
                *delete.record(held).expect("preflighted retirement record") =
                    Record::Retired(receipt);
                return Ok(None);
            };
            let recoverable = state.check_ordinary().is_err();
            if recoverable
                && holding
                    .content
                    .as_ref()
                    .map(|content| content.disposition())
                    != Some(ContentDisposition::Candidate)
            {
                // A Resident waits here for its exact approved Preserve or
                // Discard. DELETE alone does not surrender content.
                return Err(Error::Conflict);
            }
            Ok(Some(Candidate {
                range: holding.range,
                next,
                holding: HoldingRef::new(self, at).candidate(holding.cell.reference()),
                recoverable,
            }))
        })??;
        let Some(candidate) = next else {
            return Ok(None);
        };

        let at = candidate.holding.at();
        let maintenance = self.with_holding(at, mode, |held, cell| {
            let binding = self.locked(held)?.original(at)?.maintenance;
            match (binding, cell.current_maintenance(held)?) {
                (None, None) => Ok(None),
                (Some(binding), Some((round, MaintenancePhase::Quiescent { after }))) => {
                    Ok(Some((binding.request(), round, after)))
                }
                (Some(_), Some(_)) => Err(crate::basis::cell::Error::Access.into()),
                _ => Err(Error::Conflict),
            }
        })?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        candidate.holding.plan(&mut plan);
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
            let turn = super::FlatTurn::new(held);
            let cell = candidate.holding.cell(held)?;
            let state = self.locked(held)?;
            if state.retirement_cursor() != Some(candidate.next) {
                return Err(Error::Gone);
            }
            let original = state.original(at)?;
            if original.range != candidate.range {
                return Err(Error::Gone);
            }
            let content = if candidate.recoverable {
                let (_, maintenance, after) = maintenance.ok_or(Error::Conflict)?;
                if !core::ptr::eq(state.recovery_return()?, delete.owner) {
                    return Err(Error::Scope);
                }
                let boundary = ContentBoundary {
                    held: at,
                    maintenance,
                    after,
                };
                let (index, content) = state.content_and_holding(at)?;
                if content.disposition() != ContentDisposition::Candidate {
                    return Err(Error::Conflict);
                }
                Some((boundary, index.plan_cancel(turn, at, content, boundary)?))
            } else {
                state.check_ordinary()?;
                None
            };
            returning.check_empty(held)?;
            if let Some((ticket, round, after)) = maintenance {
                self.finish_settlement(
                    held,
                    at,
                    cell,
                    round,
                    after,
                    ticket,
                    super::maintenance::Settlement::Delete(delete),
                )?;
            } else {
                cell.check_open(held)?;
            }
            let state = self.locked(held).expect("original Flat still protected");
            if let Some((boundary, cancellation)) = content {
                state.finish_candidate_withdrawal(turn, boundary.held, cancellation);
            }
            let disposition = state.settle_retirement_holding(at, candidate.range);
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
