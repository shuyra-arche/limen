//! The single reserved request and retained result of a fixed local Route.
use super::route::{Grant, Route, RouteId};
use crate::basis::{
    cage::{CageLocator, LocalHandle},
    pend::{HoldingAccess, PendId},
    room::Occupancy,
    sign::{Member, RegistrationId},
};
use limen_treaty::{
    model::Handle,
    reply::{Phase, Tag, Transport},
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
    Interrupt(limen_treaty::units::communication::interrupt::Operation),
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
    Word(u64),
    Identity([u64; 2]),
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
    pub(crate) fn tag(self) -> Tag {
        Tag::new(
            Transport::Ok,
            if matches!(self, Self::Rejected(_)) {
                Phase::Rejected
            } else {
                Phase::Done
            },
        )
    }

    pub(crate) fn words(self, body: bool) -> [u64; 3] {
        let tag = self.tag();
        if !body {
            return [tag.encode(), 0, 0];
        }
        match self {
            Self::Word(value) => [tag.encode(), value, 0],
            Self::Identity([a, b]) | Self::Wait([a, b]) => [tag.encode(), a, b],
            Self::Done => [tag.encode(), 0, 0],
            Self::Inspected(_) => [
                tag.with_transport(Transport::OutputSize).encode(),
                InspectRoute::OUTPUT_BYTES,
                0,
            ],
            Self::Rejected(reason) => [tag.encode(), reason as u64, 0],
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
                Ok([Tag::new(Transport::Ok, Phase::Forgotten).encode(), 0, 0])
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
