//! Progress the accepted DELETE under the original Flat protection.

use limen_treaty::model::{PageOffset, PageRange};

use super::{
    CareReceiver, Error, Flat, HeldAt, SlotRecord, State, TurnMode, TurnWorkspace,
    data::{Boundary, Residence},
    slot::reference::{SlotLocator, SlotPlan},
};
use crate::basis::cell::{CareId, CarePhase, CellId, CellReturn};

mod record;
mod returning;
use record::Record;
pub use record::{DeleteReceipt, FlatDelete, FlatRetirement, RecoveryDeleteReceiver};
pub use returning::FlatReturn;

/// Only the checked head of the retiring index can advance DELETE.
pub(super) struct RetirementStep {
    at: HeldAt,
    range: PageRange,
}

impl RetirementStep {
    pub(super) fn advance(self, state: &mut State) {
        assert!(state.retirement_cursor().is_some());
        assert!(state.original(self.at).is_err());
        state.instance_mut().expect("original Flat").lifecycle =
            super::Lifecycle::Retiring(self.range.end());
    }
}

struct Candidate {
    range: PageRange,
    next: PageOffset,
    slot: SlotPlan,
    returning: Option<&'static CellReturn>,
}

/// The result of one bounded DELETE step, not a physical refund receipt.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RetirementProgress {
    /// The exact Cell was received by this DELETE's dedicated FlatReturn.
    LocalReturn(CellId),
    /// The exact Cell was received by its independently prepaid CellReturn.
    OriginalReturn(CellId),
    /// No SlotRecord remains to be withdrawn; original source refunds may continue.
    Retired,
}

/// Maintenance still owed by the SlotRecord at the accepted DELETE cursor.
/// Observing an accepted receiver does not prove its effect has completed.
pub struct RetirementMaintenance {
    pub held: HeldAt,
    pub round: CareId,
    pub request: super::CareRequestId,
    pub phase: CarePhase,
    pub receiver: Option<CareReceiver>,
}

impl State {
    fn retirement_cursor(&self) -> Option<PageOffset> {
        match self.instance.as_ref()?.lifecycle {
            super::Lifecycle::Retiring(next) => Some(next),
            _ => None,
        }
    }

    fn begin_retirement(&mut self) {
        let instance = self.instance_mut().expect("preflighted Flat");
        assert!(instance.lifecycle == super::Lifecycle::Living);
        instance.lifecycle = super::Lifecycle::Retiring(PageOffset::new(0));
    }

    fn finish_retirement(&mut self) -> Result<(), Error> {
        if self.retirement_cursor().is_none() {
            return Err(Error::Scope);
        }
        assert!(self.slots.is_empty());
        let instance = self.instance()?;
        if instance.span.is_some()
            || instance
                .source
                .as_ref()
                .is_some_and(|s| !s.decisions_settled())
        {
            return Err(Error::Conflict);
        }
        self.instance_mut()?.lifecycle = super::Lifecycle::Retired;
        Ok(())
    }

    fn retirement_slot(&self) -> Option<(HeldAt, &SlotRecord)> {
        self.slots.lower_bound(self.retirement_cursor()?)
    }

    pub(super) fn check_retirement_cursor(
        &self,
        expected: HeldAt,
    ) -> Result<RetirementStep, Error> {
        if self.retirement_cursor().is_none() {
            return Err(Error::Scope);
        }
        let (at, slot) = self.retirement_slot().ok_or(Error::Gone)?;
        if at != expected {
            return Err(Error::Scope);
        }
        Ok(RetirementStep {
            at,
            range: slot.range,
        })
    }
}

impl Flat {
    /// Rediscover maintenance from the accepted DELETE record without a
    /// caller's request, controller or saved copy of either SlotRecord.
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
            Ok::<_, Error>(state.retirement_slot().map(|(at, _)| at))
        })??;
        let Some(expected) = expected else {
            return delete.owner.record.acquire(|record| match *record {
                Record::Shutting(binding) if binding.id == self.id => Ok(None),
                Record::Retired(receipt) if receipt.flat == self.id => Ok(None),
                _ => Err(Error::Scope),
            })?;
        };
        self.with_slot_plan::<3, 0, _>(
            expected,
            mode,
            |plan| {
                delete.plan(plan);
                Ok(())
            },
            |held, cell| {
                delete.check_accepted(held, self.id)?;
                self.locked(held)?.check_retirement_cursor(expected)?;
                let binding = self.locked(held)?.original(expected)?.care();
                let Some((round, phase)) = cell.current_maintenance(held)? else {
                    return if binding.is_none() {
                        Ok(None)
                    } else {
                        Err(Error::Conflict)
                    };
                };
                let binding = binding.ok_or(Error::Conflict)?;
                let receiver = binding.receiver();
                if let CarePhase::Accessing { access } = phase {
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

    /// Accept the exact retirement owner or its appointed recoverable DELETE role.
    pub fn begin_delete(&self, delete: FlatDelete, mode: TurnMode) -> Result<(), Error> {
        if delete.flat != self.id {
            return Err(Error::Scope);
        }
        let mut workspace = TurnWorkspace::<6>::new();
        let mut pins = [const { None }; 1];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state).expect("original Flat");
        delete.plan(&mut plan);
        let original = delete.owner.record.acquire(|record| {
            if !record.belongs_to(delete.flat) {
                return Err(Error::Gone);
            }
            match *record {
                Record::Held { grant, .. } => Ok(grant),
                Record::Shutting(_) => Ok(None),
                _ => Err(Error::Gone),
            }
        })??;
        if let Some(holding) = original {
            holding.plan_retirement(&mut plan)?;
        }
        plan.acquire(mode, |held| {
            let (binding, grant) = match *delete.record(held)? {
                Record::Held { binding, grant } => (binding, grant),
                Record::Shutting(_) => return Ok(()),
                Record::Retired(_) => return Err(Error::Gone),
                Record::Vacant => unreachable!("validated retirement record"),
            };
            let state = self.locked(held)?;
            state.check_open()?;
            let instance = state.instance()?;
            if !core::ptr::eq(instance.retirement, delete.owner)
                || instance.source.is_some() != grant.is_some()
            {
                return Err(Error::Scope);
            }
            if let Some(holding) = grant {
                // The dedicated retirement owner consented during publication.
                // Closing the source cannot strand this prepaid obligation.
                holding.release_and_acknowledge_locked(held)?;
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
    ) -> Result<RetirementProgress, Error> {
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
            let Some((at, slot)) = state.retirement_slot() else {
                state.finish_retirement()?;
                let receipt = DeleteReceipt { flat: self.id };
                *delete.record(held).expect("preflighted retirement record") =
                    Record::Retired(receipt);
                return Ok(None);
            };
            if matches!(slot.residence(), Some(Residence::Resident(_))) {
                // A Resident waits here for its exact approved Preserve or
                // Discard. DELETE alone does not surrender content.
                return Err(Error::Conflict);
            }
            let returning = slot.cell.prepaid_return();
            Ok(Some(Candidate {
                range: slot.range,
                next,
                slot: SlotLocator::new(self, at).candidate(slot.cell.reference()),
                returning,
            }))
        })??;
        let Some(candidate) = next else {
            return Ok(RetirementProgress::Retired);
        };

        let at = candidate.slot.at();
        let maintenance = self.with_slot(at, mode, |held, cell| {
            let binding = self.locked(held)?.original(at)?.care();
            match (binding, cell.current_maintenance(held)?) {
                (None, None) => Ok(None),
                (Some(binding), Some((round, CarePhase::Quiescent { after }))) => {
                    Ok(Some((binding.request(), round, after)))
                }
                (Some(_), Some(_)) => Err(crate::basis::cell::Error::Access.into()),
                _ => Err(Error::Conflict),
            }
        })?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        candidate.slot.plan(&mut plan);
        delete.plan(&mut plan);
        let returning = candidate.returning.unwrap_or(&delete.owner.returning);
        returning.plan(&mut plan);
        if let Some((ticket, _, _)) = maintenance {
            ticket.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            if !matches!(*delete.record(held)?, Record::Shutting(_)) {
                return Err(Error::Gone);
            }
            let turn = super::FlatTurn::new(held);
            let cell = candidate.slot.cell(held)?;
            let state = self.locked(held)?;
            if state.retirement_cursor() != Some(candidate.next) {
                return Err(Error::Gone);
            }
            let cursor = state.check_retirement_cursor(at)?;
            if cursor.range != candidate.range {
                return Err(Error::Gone);
            }
            let slot = state.original(at)?;
            let prepaid = slot.cell.prepaid_return();
            if prepaid.map(core::ptr::from_ref) != candidate.returning.map(core::ptr::from_ref) {
                return Err(Error::Scope);
            }
            if !core::ptr::eq(state.instance()?.retirement, delete.owner) {
                return Err(Error::Scope);
            }
            let content = match slot.residence() {
                Some(Residence::Resident(_)) => return Err(Error::Conflict),
                Some(Residence::Candidate) => {
                    let (_, maintenance, after) = maintenance.ok_or(Error::Conflict)?;
                    let boundary = Boundary {
                        held: at,
                        maintenance,
                        after,
                    };
                    let (index, content) = state.decisions_and_data(at)?;
                    Some((boundary, content.plan_cancel(index, turn, at, boundary)?))
                }
                None => {
                    state.check_ordinary()?;
                    None
                }
            };
            returning.check_disposition(held, cell.id(), prepaid)?;
            let disposition = if let Some((ticket, round, after)) = maintenance {
                let exit = self.check_settlement(
                    held,
                    at,
                    cell,
                    round,
                    after,
                    ticket,
                    super::care::Settlement::Delete(delete),
                )?;
                Self::commit_cell_exit(held, cell, &exit)?;
                let settled = content.map(|(boundary, cancellation)| {
                    self.locked(held)
                        .expect("original Flat still protected")
                        .finish_candidate_withdrawal(turn, boundary, cancellation)
                });
                self.consume_maintained(held, exit, settled)
            } else {
                cell.check_open(held)?;
                let disposition = self
                    .locked(held)
                    .expect("original Flat still protected")
                    .remove(at);
                disposition
                    .shut_disposition(held)
                    .expect("preflighted open Cell");
                disposition
            };
            let id = disposition.id();
            returning.receive_disposition(held, disposition);
            cursor.advance(self.locked(held).expect("protected Flat"));
            Ok(if prepaid.is_some() {
                RetirementProgress::OriginalReturn(id)
            } else {
                RetirementProgress::LocalReturn(id)
            })
        })?
    }
}
