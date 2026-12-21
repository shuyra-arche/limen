//! Consent belongs to one request generation. Freeze binds that generation
//! to the Slot and transfers current control to the Cell. Only a successful
//! physical handoff consumes the original successor's consent.

use crate::{
    basis::{
        care::{CareId, CareMode},
        material::{CellLocator, grip},
        pend::{HoldingAccess, HoldingIdentity, Observe},
    },
    utils::{
        identity::treaty::{Outcome, Use},
        sync::treaty::TurnAccess,
    },
};

use super::{CareControl, FlatPermit, Successor};
use crate::basis::hold::{
    Error, Flat, HeldAt,
    result::{Prepaid, Request, RequestId},
};

/// Prepaid storage for one offer, active request or unacknowledged result.
pub type CareRequest = Request<Work, CareReceipt>;
pub type CareRequestId = RequestId<Work, CareReceipt>;

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Offer {
    held: HeldAt,
    mode: CareMode,
    current: HoldingIdentity,
    successor: Successor,
}

/// The Slot binds this request and the Cell owns the exact round and
/// current controller. Only the unconsumed consent or its result lives
/// here. Candidate and DELETE rounds start without a successor.
pub struct Active {
    round: CareId,
    takeover: Outcome<Successor, ()>,
}

impl Active {
    fn taken_over(&self) -> bool {
        matches!(self.takeover, Outcome::Ready(()))
    }

    pub(super) fn receipt(
        &self,
        held: HeldAt,
        after: Option<grip::Id>,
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

pub enum Work {
    Offered(Offer),
    Consented(Offer),
    Active(Active),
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
    pub after: Option<grip::Id>,
    pub result: CareResult,
    pub taken_over: bool,
}

impl CareRequest {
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
        let request = held
            .access(&self.state)
            .expect("original maintenance request");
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
        Ok(CareRequestId::at(self, generation))
    }
}

impl CareRequestId {
    fn read(self, request: &Prepaid<Work, CareReceipt>) -> Result<Use<&Work, &CareReceipt>, Error> {
        request.read(self.generation()).ok_or(Error::Scope)
    }

    fn consent(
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
        *request.work_mut(self.generation()) = Work::Consented(offer);
        Ok(())
    }

    /// The Slot and both live roots were rechecked by the ordinary
    /// or Resident admission path in this same Turn. No request changes
    /// until the original physical Cell accepts the freeze.
    pub(super) fn begin_consented(
        self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        at: HeldAt,
        cell: CellLocator,
        current: HoldingIdentity,
        successor: Successor,
    ) -> Result<CareId, Error> {
        let Use::Pending(Work::Consented(offer)) = self.read(self.position(held))? else {
            return Err(Error::Conflict);
        };
        if offer.held != at || offer.current != current || offer.successor != successor {
            return Err(Error::Scope);
        }
        let offer = *offer;
        flat.check_unmaintained(held, at)?;
        let round = cell.begin_maintenance(held, offer.mode, current)?;
        flat.bind_request(held, at, self);
        let work = self.position(held).work_mut(self.generation());
        assert!(matches!(work, Work::Consented(original) if *original == offer));
        *work = Work::Active(Active {
            round,
            takeover: Outcome::Pending(offer.successor),
        });
        Ok(round)
    }

    /// Consent can be repeated until Begin. Taking over instead names an
    /// active round and consumes exactly the successor accepted before it.
    pub(super) fn succeed_held(
        self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        at: HeldAt,
        cell: CellLocator,
        round: Option<CareId>,
        successor: CareControl,
    ) -> Result<(), Error> {
        let Some(round) = round else {
            return self.consent(held, at, successor.successor());
        };
        flat.bound_care(held, at, cell, self)?;
        if self.active(held, round)?.takeover.pending() != Some(&successor.successor()) {
            return Err(Error::Scope);
        }
        cell.takeover_maintenance(held, round, successor.identity())?;
        let Work::Active(active) = self.position(held).work_mut(self.generation()) else {
            unreachable!("checked active request");
        };
        active.takeover.resolve(());
        Ok(())
    }

    pub(super) fn control_successor(self) -> Result<Successor, Error> {
        self.storage()
            .state
            .acquire(|request| match self.read(request)? {
                Use::Pending(Work::Consented(offer)) => Ok(offer.successor),
                _ => Err(Error::Conflict),
            })?
    }

    pub(crate) fn ordinary_successor(self) -> Result<HoldingAccess<FlatPermit, Observe>, Error> {
        match self.control_successor()? {
            Successor::Ordinary(reference) => Ok(reference),
            Successor::Recovery(_) => Err(Error::Scope),
        }
    }

    // A Candidate or an accepted DELETE has its own withdrawal path.
    pub(in crate::basis::hold) fn start_independent(
        self,
        held: &mut TurnAccess<'_>,
        round: CareId,
    ) {
        self.position(held).publish(
            self.generation(),
            Work::Active(Active {
                round,
                takeover: Outcome::Vacant,
            }),
        );
    }

    pub(super) fn active<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        round: CareId,
    ) -> Result<&'a Active, Error> {
        match self.read(self.position(held))? {
            Use::Pending(Work::Active(active)) if active.round == round => Ok(active),
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn finish(self, held: &mut TurnAccess<'_>, receipt: CareReceipt) {
        let request = self.position(held);
        assert!(matches!(
            request.work_mut(self.generation()),
            Work::Active(active) if active.round == receipt.round
                && active.taken_over() == receipt.taken_over
        ));
        request.resolve(self.generation(), receipt);
    }

    /// Read the retained decision by its exact request identity. Looking up
    /// the original Cell or Slot is unnecessary after a successful exit.
    pub fn observe(self) -> Result<CareRequestState, Error> {
        self.storage().state.acquire(|request| {
            Ok(match self.read(request)? {
                Use::Pending(Work::Offered(_)) => CareRequestState::Offered,
                Use::Pending(Work::Consented(_)) => CareRequestState::Consented,
                Use::Pending(Work::Active(active)) => CareRequestState::Active(active.round),
                Use::Ready(receipt) => CareRequestState::Done(*receipt),
            })
        })?
    }

    /// Read the original accepted takeover decision after a lost return.
    pub fn takeover_recorded(self) -> Result<bool, Error> {
        self.storage()
            .state
            .acquire(|request| match self.read(request)? {
                Use::Pending(Work::Active(active)) => Ok(active.taken_over()),
                Use::Ready(receipt) => Ok(receipt.taken_over),
                _ => Err(Error::Conflict),
            })?
    }

    /// An unbegun offer carries no accepted obligation and can be withdrawn
    /// by the original offerer even when the Slot or its grant is gone.
    pub fn cancel(self, current: impl Into<CareControl>) -> Result<(), Error> {
        let current = current.into().identity();
        self.storage()
            .state
            .acquire(|request| match self.read(request)? {
                Use::Pending(Work::Offered(offer)) | Use::Pending(Work::Consented(offer))
                    if offer.current == current =>
                {
                    request.cancel(self.generation());
                    Ok(())
                }
                _ => Err(Error::Scope),
            })?
    }

    /// Only an acknowledged exact terminal result returns the result slot.
    pub fn acknowledge(self, receipt: CareReceipt) -> Result<(), Error> {
        self.storage()
            .state
            .acquire(|request| match self.read(request)? {
                Use::Ready(original) if *original == receipt => {
                    request.acknowledge(self.generation())
                }
                _ => Err(Error::Scope),
            })?
    }
}
