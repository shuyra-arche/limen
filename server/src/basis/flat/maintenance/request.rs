//! Resident consent, active request and historical maintenance result.

use core::{fmt, ptr};

use crate::{
    basis::cell::{AccessId, CellId, MaintenanceId, MaintenanceMode},
    metal::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnLock, TurnPlan},
    },
};

use super::super::{Error, HeldAt};
use super::control::ControlObservation;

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

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) enum Control {
    Consented {
        current: ControlObservation,
        successor: ControlObservation,
    },
    TakenOver(ControlObservation),
    Candidate(ControlObservation),
    Delete(ControlObservation),
}

impl Control {
    pub(in crate::basis::flat) fn current(self) -> ControlObservation {
        match self {
            Self::Consented { current, .. }
            | Self::TakenOver(current)
            | Self::Candidate(current)
            | Self::Delete(current) => current,
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::flat) struct Active {
    held: HeldAt,
    cell: CellId,
    round: MaintenanceId,
    pub(in crate::basis::flat) control: Control,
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
            taken_over: matches!(self.control, Control::TakenOver(_)),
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
            control: Control::Consented {
                current: offer.current,
                successor: offer.successor,
            },
        });
    }

    pub(in crate::basis::flat) fn start_independent(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        round: MaintenanceId,
        control: Control,
    ) {
        let request = held
            .access(&self.request.0)
            .expect("preflighted maintenance request");
        assert!(matches!(request.phase, Phase::Empty) && request.observers == 0);
        assert!(matches!(
            control,
            Control::Candidate(_) | Control::Delete(_)
        ));
        assert_eq!(Generation::next(request.generation), Some(self.generation));
        request.generation = Some(self.generation);
        request.phase = Phase::Active(Active {
            held: at,
            cell,
            round,
            control,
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
            matches!(active.control, Control::Consented { successor: expected, .. } if expected == successor)
        );
        active.control = Control::TakenOver(successor);
    }

    pub(super) fn finish(self, held: &mut TurnAccess<'_>, receipt: MaintenanceReceipt) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        assert!(matches!(
            request.phase,
            Phase::Active(active) if active.held == receipt.held
                && active.round == receipt.round
                && matches!(active.control, Control::TakenOver(_)) == receipt.taken_over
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
                Phase::Active(active) => Ok(matches!(active.control, Control::TakenOver(_))),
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
