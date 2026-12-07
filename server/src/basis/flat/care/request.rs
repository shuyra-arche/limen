//! Resident consent, active request and historical maintenance result.

use core::{fmt, ptr};

use crate::{
    basis::cell::{
        AccessCursor, AccessId, CellId, MaintenanceId, MaintenanceMode, MaintenancePhase,
    },
    metal::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan},
    },
};

use super::super::{Error, Flat, HeldAt};
use super::control::ControlObservation;
use crate::metal::memory::access::treaty::ram::synchronize_coherent;

/// Prepaid storage for one offer, active request or unacknowledged result.
pub struct MaintenanceRequest(TurnLock<Request>);

struct Request {
    generation: Option<Generation>,
    phase: Phase,
    observers: usize,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) struct Offer {
    held: HeldAt,
    cell: CellId,
    pub(in crate::basis::flat) mode: MaintenanceMode,
    current: ControlObservation,
    successor: ControlObservation,
}

/// Only a bilateral Pact can hand control to a consented successor.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Duty {
    Pact(Pact),
    Candidate(ControlObservation),
    Delete(ControlObservation),
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Pact {
    Original {
        current: ControlObservation,
        successor: ControlObservation,
    },
    TakenOver(ControlObservation),
}

impl Duty {
    pub(in crate::basis::flat) fn current(self) -> ControlObservation {
        match self {
            Self::Pact(Pact::Original { current, .. } | Pact::TakenOver(current))
            | Self::Candidate(current)
            | Self::Delete(current) => current,
        }
    }

    fn taken_over(self) -> bool {
        matches!(self, Self::Pact(Pact::TakenOver(_)))
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) struct Active {
    held: HeldAt,
    cell: CellId,
    round: MaintenanceId,
    pub(in crate::basis::flat) duty: Duty,
}

impl Active {
    pub(super) fn receipt(
        self,
        after: Option<AccessId>,
        result: MaintenanceResult,
    ) -> MaintenanceReceipt {
        MaintenanceReceipt {
            held: self.held,
            round: self.round,
            after,
            result,
            taken_over: self.duty.taken_over(),
        }
    }
}

#[derive(Clone, Copy)]
enum Phase {
    Empty,
    Offered(Offer),
    Consented(Offer),
    Active(Active),
    Done(MaintenanceReceipt),
}

#[derive(Clone, Copy)]
pub struct MaintenanceRequestId {
    request: &'static MaintenanceRequest,
    generation: Generation,
}

impl PartialEq for MaintenanceRequestId {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.request, other.request) && self.generation == other.generation
    }
}

impl Eq for MaintenanceRequestId {}

impl fmt::Debug for MaintenanceRequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MaintenanceRequestId")
            .field("request", &ptr::from_ref(self.request))
            .field("generation", &self.generation)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenanceRequestState {
    Offered,
    Consented,
    Active(MaintenanceId),
    Done(MaintenanceReceipt),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenanceResult {
    Opened,
    Released,
    Converted,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaintenanceReceipt {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub result: MaintenanceResult,
    pub taken_over: bool,
}

impl MaintenanceRequest {
    pub const fn new() -> Self {
        Self(TurnLock::new(Request {
            generation: None,
            phase: Phase::Empty,
            observers: 0,
        }))
    }

    pub(crate) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.0).expect("original maintenance request");
    }

    /// The Flat has validated both roots against the full original Holding.
    /// Only the separately held successor can accept the resulting offer.
    pub(in crate::basis::flat) fn offer(
        &'static self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        mode: MaintenanceMode,
        current: ControlObservation,
        successor: ControlObservation,
    ) -> Result<MaintenanceRequestId, Error> {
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
        let generation = match request.phase {
            Phase::Empty if request.observers == 0 => {
                let generation = Generation::next(request.generation).ok_or(Error::Exhausted)?;
                request.generation = Some(generation);
                request.phase = Phase::Offered(offer);
                generation
            }
            Phase::Offered(original) | Phase::Consented(original) if original == offer => {
                request.generation.expect("original maintenance offer")
            }
            _ => return Err(Error::Conflict),
        };
        Ok(MaintenanceRequestId {
            request: self,
            generation,
        })
    }

    /// Reserve the next request identity without publishing any state.
    /// Its caller holds this position until the accompanying Cell commits.
    pub(in crate::basis::flat) fn preflight(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<MaintenanceRequestId, Error> {
        let request = held.access(&self.0).ok_or(Error::Scope)?;
        if !matches!(request.phase, Phase::Empty) || request.observers != 0 {
            return Err(Error::Conflict);
        }
        let generation = Generation::next(request.generation).ok_or(Error::Exhausted)?;
        Ok(MaintenanceRequestId {
            request: self,
            generation,
        })
    }
}

impl Default for MaintenanceRequest {
    fn default() -> Self {
        Self::new()
    }
}

impl MaintenanceRequestId {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.request.plan(plan);
    }

    fn check(self, request: &Request) -> Result<(), Error> {
        if request.generation != Some(self.generation) || matches!(request.phase, Phase::Empty) {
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
        let offer = match request.phase {
            Phase::Offered(offer) | Phase::Consented(offer) => offer,
            _ => return Err(Error::Conflict),
        };
        if offer.held != at || offer.cell != cell || offer.successor != successor {
            return Err(Error::Scope);
        }
        request.phase = Phase::Consented(offer);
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
        let Phase::Consented(offer) = self.original(held)?.phase else {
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
            match request.phase {
                Phase::Consented(offer) => Ok(offer.successor),
                _ => Err(Error::Conflict),
            }
        })?
    }

    pub(in crate::basis::flat) fn start(
        self,
        held: &mut TurnAccess<'_>,
        offer: Offer,
        round: MaintenanceId,
    ) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        assert!(matches!(request.phase, Phase::Consented(original) if original == offer));
        request.phase = Phase::Active(Active {
            held: offer.held,
            cell: offer.cell,
            round,
            duty: Duty::Pact(Pact::Original {
                current: offer.current,
                successor: offer.successor,
            }),
        });
    }

    pub(in crate::basis::flat) fn start_independent(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        round: MaintenanceId,
        duty: Duty,
    ) {
        let request = held
            .access(&self.request.0)
            .expect("preflighted maintenance request");
        assert!(matches!(request.phase, Phase::Empty) && request.observers == 0);
        assert!(matches!(duty, Duty::Candidate(_) | Duty::Delete(_)));
        assert_eq!(Generation::next(request.generation), Some(self.generation));
        request.generation = Some(self.generation);
        request.phase = Phase::Active(Active {
            held: at,
            cell,
            round,
            duty,
        });
    }

    pub(in crate::basis::flat) fn active(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        round: MaintenanceId,
    ) -> Result<Active, Error> {
        match self.original(held)?.phase {
            Phase::Active(active)
                if active.held == at && active.cell == cell && active.round == round =>
            {
                Ok(active)
            }
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn record_takeover(
        self,
        held: &mut TurnAccess<'_>,
        original: Active,
        successor: ControlObservation,
    ) {
        let request = self.original(held).expect("preflighted active request");
        let Phase::Active(active) = &mut request.phase else {
            unreachable!("preflighted active request");
        };
        assert!(*active == original);
        assert!(
            matches!(active.duty, Duty::Pact(Pact::Original { successor: expected, .. }) if expected == successor)
        );
        active.duty = Duty::Pact(Pact::TakenOver(successor));
    }

    pub(super) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        control: ControlObservation,
        receipt: MaintenanceReceipt,
    ) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        assert!(matches!(
            request.phase,
            Phase::Active(active) if active.held == receipt.held
                && active.round == receipt.round
                && active.duty.current() == control
                && active.duty.taken_over() == receipt.taken_over
        ));
        request.phase = Phase::Done(receipt);
    }

    /// Read the retained decision by its exact request identity. Looking up
    /// the original Cell or Holding is unnecessary after a successful exit.
    pub fn observe(self) -> Result<MaintenanceRequestState, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            Ok(match request.phase {
                Phase::Empty => unreachable!("validated maintenance request"),
                Phase::Offered(_) => MaintenanceRequestState::Offered,
                Phase::Consented(_) => MaintenanceRequestState::Consented,
                Phase::Active(active) => MaintenanceRequestState::Active(active.round),
                Phase::Done(receipt) => MaintenanceRequestState::Done(receipt),
            })
        })?
    }

    pub(crate) fn observed(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let request = self.original(held).map_err(|_| Error::Gone)?;
        Ok(matches!(request.phase, Phase::Done(_)))
    }

    pub(crate) fn retain_observation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let request = self.original(held).map_err(|_| Error::Gone)?;
        request.observers = request.observers.checked_add(1).ok_or(Error::Capacity)?;
        Ok(())
    }

    pub(crate) fn release_observation(self, held: &mut TurnAccess<'_>) {
        let request = held
            .access(&self.request.0)
            .expect("original maintenance request");
        assert_eq!(request.generation, Some(self.generation));
        request.observers = request
            .observers
            .checked_sub(1)
            .expect("original observation");
    }

    /// Read the original accepted takeover decision after a lost return.
    pub fn takeover_recorded(self) -> Result<bool, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.phase {
                Phase::Active(active) => Ok(active.duty.taken_over()),
                Phase::Done(receipt) => Ok(receipt.taken_over),
                _ => Err(Error::Conflict),
            }
        })?
    }

    /// An unbegun offer carries no accepted obligation and can be withdrawn
    /// by the original offerer even when the Holding or its grant is gone.
    pub(in crate::basis::flat) fn cancel_offer(
        self,
        current: ControlObservation,
    ) -> Result<(), Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.phase {
                Phase::Offered(offer) | Phase::Consented(offer) if offer.current == current => {
                    request.phase = Phase::Empty;
                    Ok(())
                }
                _ => Err(Error::Scope),
            }
        })?
    }

    /// Only an acknowledged exact terminal result returns the result slot.
    pub fn acknowledge(self, receipt: MaintenanceReceipt) -> Result<(), Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.phase {
                Phase::Done(original) if original == receipt => {
                    if request.observers != 0 {
                        return Err(Error::Conflict);
                    }
                    request.phase = Phase::Empty;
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
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.maintenance_phase(held, id)?)
        })
    }

    /// Capture the Cell's exact round through the original Holding.
    pub fn observe_quiescence(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        mode: TurnMode,
    ) -> Result<crate::basis::cell::MaintenanceObservation, Error> {
        self.with_holding(expected, mode, |held, cell| {
            Ok(cell.quiescence_observation(held, id, after)?)
        })
    }

    /// Reacquire the single original Draining cursor, including after
    /// the discovery worker was interrupted. No new access is issued.
    pub fn maintenance_accesses(
        &self,
        expected: HeldAt,
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<AccessCursor, Error> {
        self.with_holding(expected, mode, |held, cell| {
            cell.maintenance_phase(held, id)?;
            Ok(AccessCursor::maintaining(id, cell.slot(), held)?)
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
        id: MaintenanceId,
        mode: TurnMode,
    ) -> Result<MaintenancePhase, Error> {
        let (phase, synchronize) = self.with_holding(expected, mode, |held, cell| {
            let phase = cell.maintenance_phase(held, id)?;
            if matches!(phase, MaintenancePhase::Draining { .. }) {
                return Ok((cell.advance_drain(held, id)?, false));
            }
            Ok((
                phase,
                matches!(phase, MaintenancePhase::Synchronizing { .. }),
            ))
        })?;
        if !synchronize {
            return Ok(phase);
        }
        let MaintenancePhase::Synchronizing { after } = phase else {
            unreachable!("original visibility boundary");
        };
        synchronize_coherent();
        self.with_holding(expected, mode, |held, cell| {
            Ok(unsafe { cell.finish_synchronization(held, id, after) }?)
        })
    }
}
