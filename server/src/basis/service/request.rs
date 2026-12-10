//! The single reserved request and retained result of a fixed local Route.
use super::{Error, Grant, Provision, Role, Route, RouteAccess, RouteRef};
use crate::{
    basis::{
        cage::{CageLocator, LocalHandle},
        pend::PendId,
        room::Occupancy,
        unit::ExecutionBindingId,
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};
use limen_treaty::{
    model::Handle,
    routing::{InspectRoute, InspectedRoute},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Incoming {
    pub(crate) call: Occupancy,
    pub(crate) cage: CageLocator,
    pub(crate) entry: LocalHandle,
    pub(crate) pend: PendId,
    pub(crate) operation: Operation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Submit(Handle),
    Inspect,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum History {
    InvalidSequence,
    Expired,
    AlreadyPublished,
    Closed,
    Busy,
}

#[derive(Clone, Copy)]
enum Entry {
    Received(Incoming),
    Resolved(Decision),
}

#[derive(Clone, Copy)]
pub(crate) enum Decision {
    Done,
    Inspected(InspectedRoute),
    Rejected(Rejection),
}

#[derive(Clone, Copy)]
pub(crate) enum Rejection {
    Denied = 2,
    Stale = 3,
    Capacity = 4,
    Unsupported = 5,
    NotAdmitted = 8,
    Closed = 9,
    Busy = 12,
}

impl Decision {
    pub(crate) fn words(self, body: bool) -> [u64; 3] {
        match self {
            Self::Done => [4 << 16, 0, 0],
            Self::Inspected(_) if body => [(4 << 16) | 11, InspectRoute::OUTPUT_BYTES, 0],
            Self::Inspected(_) => [4 << 16, 0, 0],
            Self::Rejected(reason) => [3 << 16, if body { reason as u64 } else { 0 }, 0],
        }
    }
}

pub(super) struct Slot {
    watermark: u64,
    current: Option<Entry>,
}

impl Slot {
    pub(super) const EMPTY: Self = Self {
        watermark: 0,
        current: None,
    };

    fn present(&self, sequence: u64) -> Result<Entry, History> {
        if sequence == 0 || sequence > self.watermark {
            return Err(History::InvalidSequence);
        }
        if sequence != self.watermark {
            return Err(History::Expired);
        }
        self.current.ok_or(History::Expired)
    }
}

impl RouteRef {
    pub(crate) fn original<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        current: ExecutionBindingId,
    ) -> Result<&'a mut Route, Error> {
        let route = self.resident(held)?;
        if route.origin != current {
            return Err(Error::Denied);
        }
        Ok(route)
    }

    fn resident<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Route, Error> {
        Ok(self.storage.resident_mut_at(held, self.origin)?)
    }
}

impl Grant {
    pub(crate) fn receipt<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        current: ExecutionBindingId,
        required: u8,
    ) -> Result<(&'a mut Route, bool), Error> {
        let Role::Receipt(rights) = self.role else {
            return Err(Error::Denied);
        };
        if rights.0 & required != required {
            return Err(Error::Denied);
        }
        Ok((self.reference.original(held, current)?, rights.0 & 2 != 0))
    }

    pub(crate) fn plan_receipt(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if !matches!(self.role, Role::Receipt(_)) {
            return Err(Error::Denied);
        }
        self.reference.plan(plan);
        Ok(())
    }
}

pub(crate) struct Next<'a>(&'a mut Slot, u64);

impl Next<'_> {
    pub(crate) fn publish(self, request: Incoming) {
        self.0.watermark = self.1;
        self.0.current = Some(Entry::Received(request));
    }
}

impl Route {
    pub(crate) fn supports_inspect(&self) -> bool {
        self.inspect
    }

    pub(crate) fn next(&mut self, sequence: u64) -> Result<Next<'_>, History> {
        let slot = &mut self.requests;
        if sequence == 0 {
            return Err(History::InvalidSequence);
        }
        if sequence <= slot.watermark {
            return Err(match slot.present(sequence) {
                Ok(_) => History::AlreadyPublished,
                Err(cause) => cause,
            });
        }
        if slot.watermark.checked_add(1) != Some(sequence) {
            return Err(History::InvalidSequence);
        }
        if !self.open {
            return Err(History::Closed);
        }
        if slot.current.is_some() {
            return Err(History::Busy);
        }
        Ok(Next(slot, sequence))
    }

    pub(crate) fn recall(
        &self,
        sequence: u64,
        wait: bool,
        body: bool,
    ) -> Result<[u64; 3], History> {
        Ok(match self.observe(sequence, wait)? {
            Some(decision) => decision.words(body),
            None => [1 << 16, 0, 0],
        })
    }

    pub(crate) fn observe(&self, sequence: u64, wait: bool) -> Result<Option<Decision>, History> {
        match self.requests.present(sequence)? {
            Entry::Received(_) if wait => Err(History::Busy),
            Entry::Received(_) => Ok(None),
            Entry::Resolved(decision) => Ok(Some(decision)),
        }
    }

    pub(crate) fn forget(&mut self, sequence: u64) -> Result<[u64; 3], History> {
        match self.requests.present(sequence)? {
            Entry::Received(_) => Err(History::Busy),
            Entry::Resolved(_) => {
                self.requests.current = None;
                Ok([6 << 16, 0, 0])
            }
        }
    }

    pub(crate) fn pending(&self) -> Option<(u64, Incoming)> {
        match self.requests.current? {
            Entry::Received(request) => Some((self.requests.watermark, request)),
            Entry::Resolved(_) => None,
        }
    }

    pub(crate) fn admit(&self) -> Result<(), Rejection> {
        self.open.then_some(()).ok_or(Rejection::Closed)
    }

    pub(crate) fn resolve(&mut self, original: (u64, Incoming), decision: Decision) {
        assert!(self.pending() == Some(original), "original request");
        self.requests.current = Some(Entry::Resolved(decision));
    }
}

impl RouteAccess {
    pub(crate) fn plan_call(&self, plan: &mut TurnPlan<'_, '_>) {
        self.publication.plan_custody(plan);
    }

    pub(crate) fn work<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
        owner: &Provision,
    ) -> Result<&'a mut Route, Error> {
        if self.id.provider != owner.namespace {
            return Err(Error::Denied);
        }
        Ok(self
            .reference
            .storage
            .retained_mut_at(held, self.reference.origin)?)
    }

    pub(crate) fn matches_route(&self, candidate: RouteRef) -> bool {
        candidate == self.reference
    }
}
