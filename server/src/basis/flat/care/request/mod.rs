//! Resident consent, active request and historical maintenance result.

use core::{fmt, ptr};

use crate::{
    basis::cell::{CareId, CareMode, CarePhase, CellId, UseCursor, UseId},
    utils::{
        identity::treaty::{Generation, LocalPosition, Outcome, Use},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan},
    },
};

use crate::basis::flat::care::control::ControlObservation;
use crate::basis::flat::{Error, Flat, HeldAt};
use metal::memory::access::treaty::ram::synchronize_coherent;

/// Prepaid storage for one offer, active request or unacknowledged result.
pub struct CareRequest(TurnLock<Request>);

type Request = LocalPosition<Phase, Observers>;
struct Observers {
    uses: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) struct Offer {
    held: HeldAt,
    cell: CellId,
    pub(in crate::basis::flat) mode: CareMode,
    current: ControlObservation,
    successor: ControlObservation,
}

/// Only an accepted successor may take over a running operation.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Duty {
    Original {
        current: ControlObservation,
        successor: ControlObservation,
    },
    TakenOver(ControlObservation),
    Candidate(ControlObservation),
    Delete(ControlObservation),
}

impl Duty {
    pub(in crate::basis::flat) fn current(self) -> ControlObservation {
        match self {
            Self::Original { current, .. }
            | Self::TakenOver(current)
            | Self::Candidate(current)
            | Self::Delete(current) => current,
        }
    }
    fn taken_over(self) -> bool {
        matches!(self, Self::TakenOver(_))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) struct Active {
    held: HeldAt,
    cell: CellId,
    round: CareId,
    pub(in crate::basis::flat) duty: Duty,
}

impl Active {
    pub(in crate::basis::flat::care) fn receipt(
        self,
        after: Option<UseId>,
        result: CareResult,
    ) -> CareReceipt {
        CareReceipt {
            held: self.held,
            round: self.round,
            after,
            result,
            taken_over: self.duty.taken_over(),
        }
    }
}

#[derive(Clone, Copy)]
enum Work {
    Offered(Offer),
    Consented(Offer),
    Active(Active),
}
type Phase = Outcome<Work, CareReceipt>;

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
        Self(TurnLock::new(Request {
            generation: None,
            state: Phase::Vacant,
            audience: Observers { uses: 0 },
        }))
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.0).expect("original maintenance request");
    }

    /// The Flat has validated both roots against the full original Slot.
    /// Only the separately held successor can accept the resulting offer.
    pub(in crate::basis::flat) fn offer(
        &'static self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        mode: CareMode,
        current: ControlObservation,
        successor: ControlObservation,
    ) -> Result<CareRequestId, Error> {
        if current.same_authority(successor) {
            return Err(Error::Scope);
        }
        let offer = Offer {
            held: at,
            cell,
            mode,
            current,
            successor,
        };
        let request = held.access(&self.0).expect("original maintenance request");
        let generation = match request.state {
            Phase::Vacant if request.audience.uses == 0 => {
                let generation = request.next_generation().ok_or(Error::Exhausted)?;
                request.advance(generation, Phase::Pending(Work::Offered(offer)));
                generation
            }
            Phase::Pending(Work::Offered(original)) | Phase::Pending(Work::Consented(original))
                if original == offer =>
            {
                request.generation.expect("original maintenance offer")
            }
            _ => return Err(Error::Conflict),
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
        if !matches!(request.state, Phase::Vacant) || request.audience.uses != 0 {
            return Err(Error::Conflict);
        }
        let generation = request.next_generation().ok_or(Error::Exhausted)?;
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

    fn check(self, request: &Request) -> Result<(), Error> {
        if request.generation != Some(self.generation) || matches!(request.state, Phase::Vacant) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    fn original<'held>(self, held: &'held mut TurnAccess<'_>) -> Result<&'held mut Request, Error> {
        let request = held
            .access(&self.request.0)
            .expect("original maintenance request");
        self.check(request)?;
        Ok(request)
    }

    pub(in crate::basis::flat) fn accept(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        successor: ControlObservation,
    ) -> Result<(), Error> {
        let request = self.original(held)?;
        let offer = match request.state {
            Phase::Pending(Work::Offered(offer)) | Phase::Pending(Work::Consented(offer)) => offer,
            _ => return Err(Error::Conflict),
        };
        if offer.held != at || offer.cell != cell || offer.successor != successor {
            return Err(Error::Scope);
        }
        request.state = Phase::Pending(Work::Consented(offer));
        Ok(())
    }

    /// Match both roots revalidated by Flat in this same Turn to the
    /// actual offer and consent.
    pub(in crate::basis::flat) fn consented_offer(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        current: ControlObservation,
        successor: ControlObservation,
    ) -> Result<Offer, Error> {
        let Phase::Pending(Work::Consented(offer)) = self.original(held)?.state else {
            return Err(Error::Conflict);
        };
        if offer.held != at
            || offer.cell != cell
            || offer.current != current
            || offer.successor != successor
        {
            return Err(Error::Scope);
        }
        Ok(offer)
    }

    pub(in crate::basis::flat) fn control_successor(self) -> Result<ControlObservation, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.state {
                Phase::Pending(Work::Consented(offer)) => Ok(offer.successor),
                _ => Err(Error::Conflict),
            }
        })?
    }

    pub(in crate::basis::flat) fn start(
        self,
        held: &mut TurnAccess<'_>,
        offer: Offer,
        round: CareId,
    ) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        assert!(
            matches!(request.state, Phase::Pending(Work::Consented(original)) if original == offer)
        );
        request.state = Phase::Pending(Work::Active(Active {
            held: offer.held,
            cell: offer.cell,
            round,
            duty: Duty::Original {
                current: offer.current,
                successor: offer.successor,
            },
        }));
    }

    pub(in crate::basis::flat) fn start_independent(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        round: CareId,
        duty: Duty,
    ) {
        let request = held
            .access(&self.request.0)
            .expect("preflighted maintenance request");
        assert!(matches!(request.state, Phase::Vacant) && request.audience.uses == 0);
        assert!(matches!(duty, Duty::Candidate(_) | Duty::Delete(_)));
        assert_eq!(request.next_generation(), Some(self.generation));
        request.advance(
            self.generation,
            Phase::Pending(Work::Active(Active {
                held: at,
                cell,
                round,
                duty,
            })),
        );
    }

    pub(in crate::basis::flat) fn active(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        round: CareId,
    ) -> Result<Active, Error> {
        match self.original(held)?.state {
            Phase::Pending(Work::Active(active))
                if active.held == at && active.cell == cell && active.round == round =>
            {
                Ok(active)
            }
            _ => Err(Error::Scope),
        }
    }

    pub(in crate::basis::flat::care) fn record_takeover(
        self,
        held: &mut TurnAccess<'_>,
        original: Active,
        successor: ControlObservation,
    ) {
        let request = self.original(held).expect("preflighted active request");
        let Phase::Pending(Work::Active(active)) = &mut request.state else {
            unreachable!("preflighted active request");
        };
        assert!(*active == original);
        assert!(
            matches!(active.duty, Duty::Original { successor: expected, .. } if expected == successor)
        );
        active.duty = Duty::TakenOver(successor);
    }

    pub(in crate::basis::flat::care) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        control: ControlObservation,
        receipt: CareReceipt,
    ) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        assert!(matches!(
            request.state,
            Phase::Pending(Work::Active(active)) if active.held == receipt.held
                && active.round == receipt.round
                && active.duty.current() == control
                && active.duty.taken_over() == receipt.taken_over
        ));
        request.state.resolve(receipt);
    }

    /// Read the retained decision by its exact request identity. Looking up
    /// the original Cell or Slot is unnecessary after a successful exit.
    pub fn observe(self) -> Result<CareRequestState, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            Ok(match request.state.use_result() {
                None => unreachable!("validated maintenance request"),
                Some(Use::Pending(Work::Offered(_))) => CareRequestState::Offered,
                Some(Use::Pending(Work::Consented(_))) => CareRequestState::Consented,
                Some(Use::Pending(Work::Active(active))) => CareRequestState::Active(active.round),
                Some(Use::Ready(receipt)) => CareRequestState::Done(*receipt),
            })
        })?
    }

    pub(crate) fn observed(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let request = self.original(held).map_err(|_| Error::Gone)?;
        Ok(matches!(request.state, Phase::Ready(_)))
    }

    pub(crate) fn retain_observation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let request = self.original(held).map_err(|_| Error::Gone)?;
        request.audience.uses = request
            .audience
            .uses
            .checked_add(1)
            .ok_or(Error::Capacity)?;
        Ok(())
    }

    pub(crate) fn release_observation(self, held: &mut TurnAccess<'_>) {
        let request = held
            .access(&self.request.0)
            .expect("original maintenance request");
        assert_eq!(request.generation, Some(self.generation));
        request.audience.uses = request
            .audience
            .uses
            .checked_sub(1)
            .expect("original observation");
    }

    /// Read the original accepted takeover decision after a lost return.
    pub fn takeover_recorded(self) -> Result<bool, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.state {
                Phase::Pending(Work::Active(active)) => Ok(active.duty.taken_over()),
                Phase::Ready(receipt) => Ok(receipt.taken_over),
                _ => Err(Error::Conflict),
            }
        })?
    }

    /// An unbegun offer carries no accepted obligation and can be withdrawn
    /// by the original offerer even when the Slot or its grant is gone.
    pub(in crate::basis::flat) fn cancel_offer(
        self,
        current: ControlObservation,
    ) -> Result<(), Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.state {
                Phase::Pending(Work::Offered(offer)) | Phase::Pending(Work::Consented(offer))
                    if offer.current == current =>
                {
                    request.state = Phase::Vacant;
                    Ok(())
                }
                _ => Err(Error::Scope),
            }
        })?
    }

    /// Only an acknowledged exact terminal result returns the result slot.
    pub fn acknowledge(self, receipt: CareReceipt) -> Result<(), Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.state {
                Phase::Ready(original) if original == receipt => {
                    if request.audience.uses != 0 {
                        return Err(Error::Conflict);
                    }
                    assert!(request.state.forget(|_| None));
                    Ok(())
                }
                _ => Err(Error::Scope),
            }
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
