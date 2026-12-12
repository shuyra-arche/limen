//! The single reserved request and retained result of a fixed local Route.
use super::Operation;
use super::route::{Grant, Route};
use crate::basis::{
    cage::{CageLocator, LocalHandle},
    pend::{HoldingAccess, PendId},
    room::Occupancy,
};
use crate::units::contract::Obligation;
use limen_treaty::{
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
pub(crate) enum History {
    InvalidSequence,
    Expired,
    AlreadyPublished,
    Closed,
    Busy,
}

pub(crate) enum Observed {
    Received,
    Admitted,
    Resolved(Decision),
}

#[derive(Clone, Copy)]
enum Entry<Q, A> {
    Received(Q),
    Admitted(A),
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

/// Forget closes new observations immediately. A prior return may still
/// need the decision, and prevents reuse until its own settlement.
#[derive(Clone, Copy)]
enum Record<Q, A> {
    Vacant,
    Retained(Entry<Q, A>),
    Returning(Decision),
}

pub(super) struct Slot<Q, A> {
    watermark: u64,
    current: Record<Q, A>,
    initial: Option<(Occupancy, Form)>,
    observer: Option<RecallWait>,
}

impl<Q: Copy, A: Copy> Slot<Q, A> {
    pub(super) const EMPTY: Self = Self {
        watermark: 0,
        current: Record::Vacant,
        initial: None,
        observer: None,
    };

    fn present(&self, sequence: u64) -> Result<Entry<Q, A>, History> {
        if sequence == 0 || sequence > self.watermark {
            return Err(History::InvalidSequence);
        }
        match self.current {
            Record::Retained(entry) if sequence == self.watermark => Ok(entry),
            _ => Err(History::Expired),
        }
    }

    fn check_next(&self, sequence: u64, open: bool) -> Result<(), History> {
        if sequence <= self.watermark {
            return match self.present(sequence) {
                Ok(_) => Err(History::AlreadyPublished),
                Err(cause) => Err(cause),
            };
        }
        if self.watermark.checked_add(1) != Some(sequence) {
            return Err(History::InvalidSequence);
        }
        if !open {
            return Err(History::Closed);
        }
        if !matches!(self.current, Record::Vacant) {
            return Err(History::Busy);
        }
        Ok(())
    }

    fn forget(&mut self, sequence: u64) -> Result<(), History> {
        let Entry::Resolved(decision) = self.present(sequence)? else {
            return Err(History::Busy);
        };
        self.current = Record::Returning(decision);
        self.retire_forgotten();
        Ok(())
    }

    fn retire_forgotten(&mut self) {
        if matches!(self.current, Record::Returning(_))
            && self.initial.is_none()
            && self.observer.is_none()
        {
            self.current = Record::Vacant;
        }
    }
}

pub(crate) struct Next<'a>(&'a mut Slot<Incoming, Obligation>, u64);

impl Next<'_> {
    pub(crate) fn publish(self, request: Incoming, form: Form) {
        self.0.watermark = self.1;
        self.0.current = Record::Retained(Entry::Received(request));
        self.0.initial = Some((request.call, form));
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
        self.requests.check_next(sequence, self.open)?;
        Ok(Next(&mut self.requests, sequence))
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
        match self.requests.current {
            Record::Retained(Entry::Resolved(decision)) | Record::Returning(decision) => {
                Some(decision)
            }
            _ => None,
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
            || self.obligation().is_some()
            || self.initial().is_some()
            || self.observer().is_some()
    }

    pub(crate) fn forget(&mut self, sequence: u64) -> Result<[u64; 3], History> {
        self.requests.forget(sequence)?;
        Ok([Tag::new(Transport::Ok, Phase::Forgotten).encode(), 0, 0])
    }

    pub(crate) fn pending(&self) -> Option<(u64, Incoming)> {
        match self.requests.current {
            Record::Retained(Entry::Received(request)) => Some((self.requests.watermark, request)),
            _ => None,
        }
    }

    pub(in crate::units) fn obligation(&self) -> Option<Obligation> {
        match self.requests.current {
            Record::Retained(Entry::Admitted(obligation)) => Some(obligation),
            _ => None,
        }
    }

    pub(in crate::units) fn accept(&mut self, original: (u64, Incoming), obligation: Obligation) {
        assert!(self.pending() == Some(original), "original request");
        self.requests.current = Record::Retained(Entry::Admitted(obligation));
    }

    pub(in crate::units) fn settle(&mut self, original: Obligation, decision: Decision) {
        assert_eq!(
            self.obligation(),
            Some(original),
            "original admitted request"
        );
        self.requests.current = Record::Retained(Entry::Resolved(decision));
    }

    pub(crate) fn admit(&self) -> Result<(), Rejection> {
        self.open.then_some(()).ok_or(Rejection::Closed)
    }

    pub(crate) fn resolve(&mut self, original: (u64, Incoming), decision: Decision) {
        assert!(self.pending() == Some(original), "original request");
        self.requests.current = Record::Retained(Entry::Resolved(decision));
    }
}

#[cfg(test)]
#[path = "../../../tests/units/request.rs"]
mod tests;
