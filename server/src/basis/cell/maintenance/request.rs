//! Resident consent and results of an ordinary Holding's maintenance round.

use core::{fmt, ptr};

use crate::{
    basis::flat::HeldAt,
    metal::sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::{
    AccessId, CellId, Control, ControlRef, Error, Generation, MaintenanceId, MaintenanceMode,
};

/// Caller-supplied resident storage for one offer, accepted round or
/// unacknowledged result. Its contents outlive the invoking stack and Cell.
pub struct MaintenanceRequest(TurnLock<Request>);

struct Request {
    generation: Option<Generation>,
    phase: Phase,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Offer {
    pub(super) held: HeldAt,
    pub(super) cell: CellId,
    pub(super) mode: MaintenanceMode,
    current: ControlRef,
    pub(super) successor: ControlRef,
}

#[derive(Clone, Copy)]
enum Phase {
    Empty,
    Offered(Offer),
    Ready(Offer),
    Active {
        offer: Offer,
        round: MaintenanceId,
        taken_over: bool,
    },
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
    Ready,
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
        }))
    }

    pub(in crate::basis) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.0).expect("original maintenance request");
    }

    /// The Flat has validated both roots against the full original Holding.
    /// Only the separately held successor can accept the resulting offer.
    pub(in crate::basis) fn offer(
        &'static self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        mode: MaintenanceMode,
        current: Control,
        successor: ControlRef,
    ) -> Result<MaintenanceRequestId, Error> {
        if current.reference() == successor {
            return Err(Error::Scope);
        }
        let offer = Offer {
            held: at,
            cell,
            mode,
            current: current.reference(),
            successor,
        };
        let request = held.access(&self.0).expect("original maintenance request");
        let generation = match request.phase {
            Phase::Empty => {
                let generation = Generation::next(request.generation).ok_or(Error::Exhausted)?;
                request.generation = Some(generation);
                request.phase = Phase::Offered(offer);
                generation
            }
            Phase::Offered(original) | Phase::Ready(original) if original == offer => {
                request.generation.expect("original maintenance offer")
            }
            _ => return Err(Error::Occupied),
        };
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
    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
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

    pub(in crate::basis) fn accept(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        successor: Control,
    ) -> Result<(), Error> {
        let request = self.original(held)?;
        let offer = match request.phase {
            Phase::Offered(offer) | Phase::Ready(offer) => offer,
            _ => return Err(Error::Access),
        };
        if offer.held != at || offer.cell != cell || offer.successor != successor.reference() {
            return Err(Error::Scope);
        }
        request.phase = Phase::Ready(offer);
        Ok(())
    }

    /// Revalidate both recorded roots in the begin Turn. This proof is
    /// required even if the successor previously accepted the offer.
    pub(super) fn ready(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        current: Control,
    ) -> Result<Offer, Error> {
        let Phase::Ready(offer) = self.original(held)?.phase else {
            return Err(Error::Access);
        };
        if offer.held != at || offer.cell != cell || offer.current != current.reference() {
            return Err(Error::Scope);
        }
        current.resolve(held)?;
        offer.successor.resolve(held)?;
        Ok(offer)
    }

    pub(in crate::basis) fn successor(self) -> Result<ControlRef, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.phase {
                Phase::Ready(offer) => Ok(offer.successor),
                _ => Err(Error::Access),
            }
        })?
    }

    pub(super) fn start(self, held: &mut TurnAccess<'_>, offer: Offer, round: MaintenanceId) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        request.phase = Phase::Active {
            offer,
            round,
            taken_over: false,
        };
    }

    pub(super) fn check_active(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        cell: CellId,
        id: MaintenanceId,
    ) -> Result<(), Error> {
        match self.original(held)?.phase {
            Phase::Active { offer, round, .. }
                if offer.held == at && offer.cell == cell && round == id =>
            {
                Ok(())
            }
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn record_takeover(self, held: &mut TurnAccess<'_>) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
        let Phase::Active { taken_over, .. } = &mut request.phase else {
            unreachable!("preflighted active request");
        };
        *taken_over = true;
    }

    pub(super) fn finish(self, held: &mut TurnAccess<'_>, receipt: MaintenanceReceipt) {
        let request = self
            .original(held)
            .expect("preflighted maintenance request");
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
                Phase::Ready(_) => MaintenanceRequestState::Ready,
                Phase::Active { round, .. } => MaintenanceRequestState::Active(round),
                Phase::Done(receipt) => MaintenanceRequestState::Done(receipt),
            })
        })?
    }

    /// Read the original accepted takeover decision after a lost return.
    pub fn takeover_recorded(self) -> Result<bool, Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.phase {
                Phase::Active { taken_over, .. } => Ok(taken_over),
                Phase::Done(receipt) => Ok(receipt.taken_over),
                _ => Err(Error::Access),
            }
        })?
    }

    /// An unbegun offer carries no accepted obligation and can be withdrawn
    /// by the original offerer even when the Holding or its grant is gone.
    pub fn cancel_offer(self, current: Control) -> Result<(), Error> {
        self.request.0.acquire(|request| {
            self.check(request)?;
            match request.phase {
                Phase::Offered(offer) | Phase::Ready(offer)
                    if offer.current == current.reference() =>
                {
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
                    request.phase = Phase::Empty;
                    Ok(())
                }
                _ => Err(Error::Scope),
            }
        })?
    }
}
