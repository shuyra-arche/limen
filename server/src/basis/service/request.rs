//! The single reserved request and retained result of a fixed local Route.
use super::{Error, Grant, Provision, Role, Route, RouteAccess, RouteId, RouteRef};
use crate::{
    basis::{
        cage::{CageLocator, LocalHandle},
        pend::{HoldingAccess, PendId},
        room::Occupancy,
        sign::{Member, RegistrationId},
        unit::ExecutionBindingId,
    },
    metal::sync::treaty::{TurnAccess, TurnPlan},
};
use limen_treaty::{
    model::Handle,
    routing::{Form, InspectRoute, InspectedRoute},
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct Incoming {
    pub(crate) call: Occupancy,
    pub(crate) cage: CageLocator,
    pub(crate) entry: LocalHandle,
    pub(crate) pend: PendId,
    pub(crate) operation: Operation,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct RecallWait {
    pub(crate) call: Occupancy,
    pub(crate) cage: CageLocator,
    pub(crate) entry: LocalHandle,
    pub(crate) holding: HoldingAccess<Grant>,
    pub(crate) buffer: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Operation {
    Submit(Handle),
    SignWait(Handle),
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct WaitTarget {
    pub(crate) route: RouteId,
    pub(crate) sequence: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct AdmittedWait {
    pub(crate) target: WaitTarget,
    pub(crate) member: Member,
    pub(crate) link: RegistrationId,
}

pub(crate) enum Observed {
    Received,
    Admitted,
    Resolved(Decision),
}

#[derive(Clone, Copy)]
enum Entry {
    Received(Incoming),
    Admitted(AdmittedWait),
    Resolved(Decision),
}

#[derive(Clone, Copy)]
pub(crate) enum Decision {
    Done,
    Wait([u64; 2]),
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
            Self::Wait([outcome, detail]) if body => [4 << 16, outcome, detail],
            Self::Done | Self::Wait(_) => [4 << 16, 0, 0],
            Self::Inspected(_) if body => [(4 << 16) | 11, InspectRoute::OUTPUT_BYTES, 0],
            Self::Inspected(_) => [4 << 16, 0, 0],
            Self::Rejected(reason) => [3 << 16, if body { reason as u64 } else { 0 }, 0],
        }
    }
}

pub(super) struct Slot {
    watermark: u64,
    current: Option<Entry>,
    initial: Option<(Occupancy, Form)>,
    observer: Option<RecallWait>,
    retained: bool,
}

impl Slot {
    pub(super) const EMPTY: Self = Self {
        watermark: 0,
        current: None,
        initial: None,
        observer: None,
        retained: false,
    };

    fn present(&self, sequence: u64) -> Result<Entry, History> {
        if sequence == 0 || sequence > self.watermark {
            return Err(History::InvalidSequence);
        }
        if sequence != self.watermark || !self.retained {
            return Err(History::Expired);
        }
        self.current.ok_or(History::Expired)
    }

    fn retire_forgotten(&mut self) {
        if !self.retained && self.initial.is_none() && self.observer.is_none() {
            self.current = None;
        }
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
        let body = self.observation(current, required)?;
        Ok((self.reference.resident(held)?, body))
    }

    pub(crate) fn observation(
        self,
        current: ExecutionBindingId,
        required: u8,
    ) -> Result<bool, Error> {
        let Role::Receipt { rights, audience } = self.role else {
            return Err(Error::Denied);
        };
        if audience != current || rights.0 & required != required {
            return Err(Error::Denied);
        }
        Ok(rights.0 & 2 != 0)
    }

    pub(crate) fn plan_receipt(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        if !matches!(self.role, Role::Receipt { .. }) {
            return Err(Error::Denied);
        }
        self.reference.plan(plan);
        Ok(())
    }
}

pub(crate) struct Next<'a>(&'a mut Slot, u64);

impl Next<'_> {
    pub(crate) fn publish(self, request: Incoming, form: Form) {
        self.0.watermark = self.1;
        self.0.current = Some(Entry::Received(request));
        self.0.initial = Some((request.call, form));
        self.0.retained = true;
    }
}

pub(crate) struct Observation<'a>(&'a mut Option<RecallWait>);

impl Observation<'_> {
    pub(crate) fn publish(self, wait: RecallWait) {
        *self.0 = Some(wait);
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

    pub(crate) fn observe(&self, sequence: u64) -> Result<Observed, History> {
        match self.requests.present(sequence)? {
            Entry::Received(_) => Ok(Observed::Received),
            Entry::Admitted(_) => Ok(Observed::Admitted),
            Entry::Resolved(decision) => Ok(Observed::Resolved(decision)),
        }
    }

    pub(crate) fn reserve_observation(
        &mut self,
        sequence: u64,
    ) -> Result<Observation<'_>, History> {
        if matches!(self.requests.present(sequence)?, Entry::Resolved(_))
            || self.requests.observer.is_some()
        {
            return Err(History::Busy);
        }
        Ok(Observation(&mut self.requests.observer))
    }

    pub(crate) fn initial(&self) -> Option<(Occupancy, Form)> {
        self.requests.initial
    }

    pub(crate) fn observer(&self) -> Option<RecallWait> {
        self.requests.observer
    }

    pub(crate) fn decision(&self) -> Option<Decision> {
        match self.requests.current? {
            Entry::Resolved(decision) => Some(decision),
            Entry::Received(_) | Entry::Admitted(_) => None,
        }
    }

    pub(crate) fn finish_return(&mut self, call: Occupancy) {
        if self.initial().is_some_and(|(original, _)| original == call) {
            self.requests.initial = None;
        } else {
            assert!(
                self.observer()
                    .is_some_and(|observer| observer.call == call)
            );
            self.requests.observer = None;
        }
        self.requests.retire_forgotten();
    }

    pub(crate) fn owes_work(&self) -> bool {
        self.pending().is_some()
            || self.admitted_wait().is_some()
            || self.initial().is_some()
            || self.observer().is_some()
    }

    pub(crate) fn forget(&mut self, sequence: u64) -> Result<[u64; 3], History> {
        match self.requests.present(sequence)? {
            Entry::Received(_) | Entry::Admitted(_) => Err(History::Busy),
            Entry::Resolved(_) => {
                self.requests.retained = false;
                self.requests.retire_forgotten();
                Ok([6 << 16, 0, 0])
            }
        }
    }

    pub(crate) fn pending(&self) -> Option<(u64, Incoming)> {
        match self.requests.current? {
            Entry::Received(request) => Some((self.requests.watermark, request)),
            Entry::Admitted(_) | Entry::Resolved(_) => None,
        }
    }

    pub(crate) fn admitted_wait(&self) -> Option<AdmittedWait> {
        match self.requests.current? {
            Entry::Admitted(wait) => Some(wait),
            _ => None,
        }
    }

    pub(crate) fn publish_wait(&mut self, original: (u64, Incoming), wait: AdmittedWait) {
        assert!(self.pending() == Some(original), "original request");
        assert_eq!(wait.target.route, self.id);
        assert_eq!(wait.target.sequence, original.0);
        self.requests.current = Some(Entry::Admitted(wait));
    }

    pub(crate) fn resolve_wait(&mut self, wait: AdmittedWait, decision: Decision) {
        assert_eq!(self.admitted_wait(), Some(wait), "original admitted Wait");
        self.requests.current = Some(Entry::Resolved(decision));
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

    pub(crate) fn matches_grant(&self, grant: Grant) -> bool {
        self.matches_route(grant.reference)
    }

    pub(crate) fn matches_route(&self, candidate: RouteRef) -> bool {
        candidate == self.reference
    }
}
