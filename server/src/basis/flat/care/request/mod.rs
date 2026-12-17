//! Resident consent, active request and historical maintenance result.

use core::{fmt, ptr};

use crate::{
    basis::{
        cell::{CareId, CareMode, CarePhase, UseCursor, UseId},
        pend::HoldingIdentity,
    },
    utils::{
        identity::treaty::{Generation, Outcome, Use},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan},
    },
};

use super::control::Successor;
use crate::basis::flat::{Error, Flat, HeldAt, result::Prepaid};
use metal::memory::access::treaty::ram::synchronize_coherent;

/// Prepaid storage for one offer, active request or unacknowledged result.
pub struct CareRequest(TurnLock<Request>);

type Request = Prepaid<Work, CareReceipt>;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Offer {
    held: HeldAt,
    pub(in crate::basis::flat) mode: CareMode,
    current: HoldingIdentity,
    successor: Successor,
}

/// The Slot binds this request and the Cell owns the exact round and
/// current controller. Only the unconsumed consent or its result lives
/// here. Candidate and DELETE rounds start without a successor.
#[derive(Clone, Copy)]
pub(super) struct Active {
    round: CareId,
    takeover: Outcome<Successor, ()>,
}

impl super::BoundRequest<'_> {
    /// The original Slot and the acting successor have been checked.
    /// A rejected physical handoff leaves the consent pending.
    pub(super) fn takeover(
        self,
        held: &mut TurnAccess<'_>,
        successor: super::CareControl,
    ) -> Result<(), Error> {
        if self.active.takeover.pending() != Some(&successor.successor()) {
            return Err(Error::Scope);
        }
        self.cell
            .takeover_maintenance(held, self.active.round, successor.identity())?;
        let ticket = self.binding.request;
        let Work::Active(active) = ticket.position(held).work_mut(ticket.generation) else {
            unreachable!("checked active request");
        };
        active.takeover.resolve(());
        Ok(())
    }
}

impl Active {
    fn taken_over(self) -> bool {
        matches!(self.takeover, Outcome::Ready(()))
    }

    pub(super) fn receipt(
        self,
        held: HeldAt,
        after: Option<UseId>,
        result: CareResult,
    ) -> CareReceipt {
        CareReceipt {
            held,
            round: self.round,
            after,
            result,
            taken_over: self.taken_over(),
        }
    }
}

#[derive(Clone, Copy)]
enum Work {
    Offered(Offer),
    Consented(Offer),
    Active(Active),
}

#[derive(Clone, Copy)]
pub struct CareRequestId {
    request: &'static CareRequest,
    generation: Generation,
}

impl PartialEq for CareRequestId {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.request, other.request) && self.generation == other.generation
    }
}

impl Eq for CareRequestId {}

impl fmt::Debug for CareRequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CareRequestId")
            .field("request", &ptr::from_ref(self.request))
            .field("generation", &self.generation)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CareRequestState {
    Offered,
    Consented,
    Active(CareId),
    Done(CareReceipt),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CareResult {
    Opened,
    Released,
    Converted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CareReceipt {
    pub held: HeldAt,
    pub round: CareId,
    pub after: Option<UseId>,
    pub result: CareResult,
    pub taken_over: bool,
}

impl CareRequest {
    pub const fn new() -> Self {
        Self(TurnLock::new(Request::EMPTY))
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.0).expect("original maintenance request");
    }

    /// The Flat has validated both roots against the full original Slot.
    /// Only the separately held successor can accept the resulting offer.
    pub(super) fn offer(
        &'static self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        mode: CareMode,
        current: HoldingIdentity,
        successor: Successor,
    ) -> Result<CareRequestId, Error> {
        let offer = Offer {
            held: at,
            mode,
            current,
            successor,
        };
        let request = held.access(&self.0).expect("original maintenance request");
        let generation = match request.pending() {
            Some((generation, Work::Offered(original) | Work::Consented(original)))
                if *original == offer =>
            {
                generation
            }
            _ => {
                let generation = request.preflight()?;
                request.publish(generation, Work::Offered(offer));
                generation
            }
        };
        Ok(CareRequestId {
            request: self,
            generation,
        })
    }

    /// Reserve the next request identity without publishing any state.
    /// Its caller holds this position until the accompanying Cell commits.
    pub(in crate::basis::flat) fn preflight(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<CareRequestId, Error> {
        let request = held.access(&self.0).ok_or(Error::Scope)?;
        let generation = request.preflight()?;
        Ok(CareRequestId {
            request: self,
            generation,
        })
    }
}

impl Default for CareRequest {
    fn default() -> Self {
        Self::new()
    }
}

impl CareRequestId {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.request.plan(plan);
    }

    fn read(self, request: &Request) -> Result<Use<'_, Work, CareReceipt>, Error> {
        request.read(self.generation).ok_or(Error::Scope)
    }

    fn position<'held>(self, held: &'held mut TurnAccess<'_>) -> &'held mut Request {
        held.access(&self.request.0)
            .expect("original maintenance request")
    }

    pub(super) fn accept(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        successor: Successor,
    ) -> Result<(), Error> {
        let request = self.position(held);
        let offer = match self.read(request)? {
            Use::Pending(Work::Offered(offer) | Work::Consented(offer)) => *offer,
            _ => return Err(Error::Conflict),
        };
        if offer.held != at || offer.successor != successor {
            return Err(Error::Scope);
        }
        *request.work_mut(self.generation) = Work::Consented(offer);
        Ok(())
    }

    /// Match both roots revalidated by Flat in this same Turn to the
    /// actual offer and consent.
    pub(super) fn consented_offer(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        current: HoldingIdentity,
        successor: Successor,
    ) -> Result<Offer, Error> {
        let Use::Pending(Work::Consented(offer)) = self.read(self.position(held))? else {
            return Err(Error::Conflict);
        };
        if offer.held != at || offer.current != current || offer.successor != successor {
            return Err(Error::Scope);
        }
        Ok(*offer)
    }

    pub(super) fn control_successor(self) -> Result<Successor, Error> {
        self.request
            .0
            .acquire(|request| match self.read(request)? {
                Use::Pending(Work::Consented(offer)) => Ok(offer.successor),
                _ => Err(Error::Conflict),
            })?
    }

    pub(super) fn start(self, held: &mut TurnAccess<'_>, offer: Offer, round: CareId) {
        let work = self.position(held).work_mut(self.generation);
        assert!(matches!(work, Work::Consented(original) if *original == offer));
        *work = Work::Active(Active {
            round,
            takeover: Outcome::Pending(offer.successor),
        });
    }

    pub(in crate::basis::flat) fn start_independent(
        self,
        held: &mut TurnAccess<'_>,
        round: CareId,
    ) {
        self.position(held).publish(
            self.generation,
            Work::Active(Active {
                round,
                takeover: Outcome::Vacant,
            }),
        );
    }

    pub(super) fn active(self, held: &mut TurnAccess<'_>, round: CareId) -> Result<Active, Error> {
        match self.read(self.position(held))? {
            Use::Pending(Work::Active(active)) if active.round == round => Ok(*active),
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn finish(self, held: &mut TurnAccess<'_>, receipt: CareReceipt) {
        let request = self.position(held);
        assert!(matches!(
            request.work_mut(self.generation),
            Work::Active(active) if active.round == receipt.round
                && active.taken_over() == receipt.taken_over
        ));
        request.resolve(self.generation, receipt);
    }

    /// Read the retained decision by its exact request identity. Looking up
    /// the original Cell or Slot is unnecessary after a successful exit.
    pub fn observe(self) -> Result<CareRequestState, Error> {
        self.request.0.acquire(|request| {
            Ok(match self.read(request)? {
                Use::Pending(Work::Offered(_)) => CareRequestState::Offered,
                Use::Pending(Work::Consented(_)) => CareRequestState::Consented,
                Use::Pending(Work::Active(active)) => CareRequestState::Active(active.round),
                Use::Ready(receipt) => CareRequestState::Done(*receipt),
            })
        })?
    }

    pub(crate) fn observed(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        self.position(held).observed(self.generation)
    }

    pub(crate) fn retain_observation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.position(held).retain(self.generation)
    }

    pub(crate) fn release_observation(self, held: &mut TurnAccess<'_>) {
        self.position(held).release(self.generation);
    }

    /// Read the original accepted takeover decision after a lost return.
    pub fn takeover_recorded(self) -> Result<bool, Error> {
        self.request
            .0
            .acquire(|request| match self.read(request)? {
                Use::Pending(Work::Active(active)) => Ok(active.taken_over()),
                Use::Ready(receipt) => Ok(receipt.taken_over),
                _ => Err(Error::Conflict),
            })?
    }

    /// An unbegun offer carries no accepted obligation and can be withdrawn
    /// by the original offerer even when the Slot or its grant is gone.
    pub(in crate::basis::flat) fn cancel_offer(
        self,
        current: HoldingIdentity,
    ) -> Result<(), Error> {
        self.request
            .0
            .acquire(|request| match self.read(request)? {
                Use::Pending(Work::Offered(offer)) | Use::Pending(Work::Consented(offer))
                    if offer.current == current =>
                {
                    request.cancel(self.generation);
                    Ok(())
                }
                _ => Err(Error::Scope),
            })?
    }

    /// Only an acknowledged exact terminal result returns the result slot.
    pub fn acknowledge(self, receipt: CareReceipt) -> Result<(), Error> {
        self.request
            .0
            .acquire(|request| match self.read(request)? {
                Use::Ready(original) if *original == receipt => {
                    request.acknowledge(self.generation)
                }
                _ => Err(Error::Scope),
            })?
    }
}

impl Flat {
    pub fn maintenance_phase(
        &self,
        expected: HeldAt,
        id: CareId,
        mode: TurnMode,
    ) -> Result<CarePhase, Error> {
        self.with_slot(expected, mode, |held, cell| {
            Ok(cell.maintenance_phase(held, id)?)
        })
    }

    /// Capture the Cell's exact round through the original Slot.
    pub fn observe_quiescence(
        &self,
        expected: HeldAt,
        id: CareId,
        after: Option<UseId>,
        mode: TurnMode,
    ) -> Result<crate::basis::cell::CareObservation, Error> {
        self.with_slot(expected, mode, |held, cell| {
            Ok(cell.quiescence_observation(held, id, after)?)
        })
    }

    /// Reacquire the single original Draining cursor, including after
    /// the discovery worker was interrupted. No new access is issued.
    pub fn maintenance_accesses(
        &self,
        expected: HeldAt,
        id: CareId,
        mode: TurnMode,
    ) -> Result<UseCursor, Error> {
        self.with_slot(expected, mode, |held, cell| {
            cell.maintenance_phase(held, id)?;
            Ok(UseCursor::maintaining(id, cell.slot(), held)?)
        })
    }

    /// Advance one original drain or visibility step. The actual empty
    /// AccessStore admits Synchronizing; a separate qualified coherent
    /// memory barrier outside Turns admits Quiescent for that same round.
    ///
    /// # Safety
    /// Only coherent Normal CPU RAM is admitted by this local profile.
    /// The original owner excludes all independent accesses (including
    /// remote processors, devices and noncoherent aliases) and keeps
    /// the backing mapping valid. All previously accepted accesses must
    /// complete their own actual retirement contracts. A fence is not
    /// a substitute for those contracts or any required cache maintenance.
    pub unsafe fn advance_maintenance(
        &self,
        expected: HeldAt,
        id: CareId,
        mode: TurnMode,
    ) -> Result<CarePhase, Error> {
        let (phase, synchronize) = self.with_slot(expected, mode, |held, cell| {
            let phase = cell.maintenance_phase(held, id)?;
            if matches!(phase, CarePhase::Draining { .. }) {
                return Ok((cell.advance_drain(held, id)?, false));
            }
            Ok((phase, matches!(phase, CarePhase::Synchronizing { .. })))
        })?;
        if !synchronize {
            return Ok(phase);
        }
        let CarePhase::Synchronizing { after } = phase else {
            unreachable!("original visibility boundary");
        };
        synchronize_coherent();
        self.with_slot(expected, mode, |held, cell| {
            Ok(unsafe { cell.finish_synchronization(held, id, after) }?)
        })
    }
}
