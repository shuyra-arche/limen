//! The single reserved request and retained result of a fixed local Route.
use super::Operation;
use super::route::{Grant, Route};
use crate::basis::{
    cage::{CageLocator, LocalHandle},
    pend::{HoldingAccess, PendId},
    room::Occupancy,
};
use crate::units::contract::Obligation;
use crate::utils::identity::treaty::{LocalPosition, Outcome, Sequence, Use};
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
    SlotOccupied,
    ObserverCapacity,
    AlreadyResolved,
    DecisionPending,
}

pub(super) enum Observed {
    Unpublished,
    Received,
    Admitted,
    Resolved(Decision),
}

#[derive(Clone, Copy)]
enum Entry<Request, Admission> {
    Received(Request),
    Admitted(Admission),
}

#[derive(Clone, Copy)]
pub(crate) enum Decision {
    Done,
    Word(u64),
    Pair([u64; 2]),
    Body(super::super::delivery::Body),
    Inspected(InspectedRoute),
    Rejected(Rejection),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
            Self::Pair([a, b]) => [tag.encode(), a, b],
            Self::Done => [tag.encode(), 0, 0],
            Self::Body(body) => [
                tag.with_transport(Transport::OutputSize).encode(),
                core::mem::size_of_val(body.words()) as u64,
                0,
            ],
            Self::Inspected(_) => [
                tag.with_transport(Transport::OutputSize).encode(),
                InspectRoute::OUTPUT_BYTES,
                0,
            ],
            Self::Rejected(reason) => [tag.encode(), reason as u64, 0],
        }
    }
}

// One owner-local sequence. Only the actual initial and observer returns
// can still need the decision after new uses have closed.
type Record<Request, Admission> = Outcome<Entry<Request, Admission>, Decision, Decision>;

pub(super) type Requests = Slot<Incoming, Obligation, (Occupancy, Form), RecallWait>;

enum Return {
    Initial,
    Observer,
}

pub(super) struct Slot<Request, Admission, Initial, Observer> {
    position: LocalPosition<Record<Request, Admission>, (), u64>,
    initial: Option<Initial>,
    observer: Option<Observer>,
}

impl<Request: Copy + Eq, Admission: Copy + Eq, Initial, Observer>
    Slot<Request, Admission, Initial, Observer>
{
    pub(super) const EMPTY: Self = Self {
        position: LocalPosition {
            generation: 0,
            audience: (),
            state: Record::Vacant,
        },
        initial: None,
        observer: None,
    };

    // Only the immediate successor is evidence of an unpublished attempt.
    // Observation never reserves that sequence or waits for a future publisher.
    fn observe(&self, sequence: u64) -> Result<Observed, History> {
        match Sequence::classify(self.position.generation, sequence) {
            Sequence::Invalid => Err(History::InvalidSequence),
            Sequence::Next => Ok(Observed::Unpublished),
            Sequence::Past => Err(History::Expired),
            Sequence::Current => match self.position.state.use_result() {
                Some(Use::Pending(Entry::Received(_))) => Ok(Observed::Received),
                Some(Use::Pending(Entry::Admitted(_))) => Ok(Observed::Admitted),
                Some(Use::Ready(decision)) => Ok(Observed::Resolved(*decision)),
                None => Err(History::Expired),
            },
        }
    }

    fn present(&self, sequence: u64) -> Result<Observed, History> {
        match self.observe(sequence)? {
            Observed::Unpublished => Err(History::InvalidSequence),
            retained => Ok(retained),
        }
    }

    fn check_next(&self, sequence: u64, open: bool) -> Result<(), History> {
        if !matches!(self.observe(sequence)?, Observed::Unpublished) {
            return Err(History::AlreadyPublished);
        }
        if !open {
            return Err(History::Closed);
        }
        if !matches!(self.position.state, Record::Vacant) {
            return Err(History::SlotOccupied);
        }
        Ok(())
    }

    fn publish(
        &mut self,
        sequence: u64,
        open: bool,
        request: Request,
        initial: Initial,
    ) -> Result<(), History> {
        self.check_next(sequence, open)?;
        self.position.generation = sequence;
        self.position.state = Record::Pending(Entry::Received(request));
        self.initial = Some(initial);
        Ok(())
    }

    fn reserve_observation(&mut self, sequence: u64) -> Result<Observation<'_, Observer>, History> {
        if matches!(self.present(sequence)?, Observed::Resolved(_)) {
            return Err(History::AlreadyResolved);
        }
        if self.observer.is_some() {
            return Err(History::ObserverCapacity);
        }
        Ok(Observation(&mut self.observer))
    }

    fn pending(&self) -> Option<(u64, Request)> {
        match self.position.state {
            Record::Pending(Entry::Received(request)) => Some((self.position.generation, request)),
            _ => None,
        }
    }

    // Before a decision the only way to lose the initial return is
    // withdrawal. After resolution, absence can also mean delivery.
    fn caller_withdrawn(&self) -> bool {
        self.initial.is_none()
            && matches!(
                self.position.state,
                Record::Pending(Entry::Received(_) | Entry::Admitted(_))
            )
    }

    fn obligation(&self) -> Option<Admission> {
        match self.position.state {
            Record::Pending(Entry::Admitted(obligation)) => Some(obligation),
            _ => None,
        }
    }

    fn accept(&mut self, original: (u64, Request), obligation: Admission) {
        assert!(self.pending() == Some(original), "original request");
        self.position.state = Record::Pending(Entry::Admitted(obligation));
    }

    fn resolve(&mut self, original: (u64, Request), decision: Decision) {
        assert!(self.pending() == Some(original), "original request");
        self.position.state.resolve(decision);
    }

    fn settle(&mut self, original: Admission, decision: Decision) {
        assert!(
            self.obligation() == Some(original),
            "original admitted request"
        );
        self.position.state.resolve(decision);
    }

    fn finish_return(&mut self, position: Return) {
        match position {
            Return::Initial => {
                self.initial.take().expect("original request return");
            }
            Return::Observer => {
                self.observer.take().expect("reserved observer return");
            }
        }
        self.retire_forgotten();
    }

    fn forget(&mut self, sequence: u64) -> Result<(), History> {
        let Observed::Resolved(_) = self.present(sequence)? else {
            return Err(History::DecisionPending);
        };
        assert!(self.position.state.forget(Some));
        self.retire_forgotten();
        Ok(())
    }

    fn retire_forgotten(&mut self) {
        if matches!(self.position.state, Record::Closing(_))
            && self.initial.is_none()
            && self.observer.is_none()
        {
            self.position.state = Record::Vacant;
        }
    }
}

pub(crate) struct Observation<'a, Observer>(&'a mut Option<Observer>);

impl<Observer> Observation<'_, Observer> {
    pub(crate) fn publish(self, wait: Observer) {
        *self.0 = Some(wait);
    }
}

impl Route {
    pub(crate) fn supports_inspect(&self) -> bool {
        self.inspect
    }

    pub(crate) fn check_next(&self, sequence: u64) -> Result<(), History> {
        self.requests.check_next(sequence, self.open)
    }

    pub(crate) fn publish_request(&mut self, sequence: u64, request: Incoming, form: Form) {
        self.requests
            .publish(sequence, self.open, request, (request.call, form))
            .expect("request checked under the same Turn");
    }

    pub(super) fn observe(&self, sequence: u64) -> Result<Observed, History> {
        self.requests.observe(sequence)
    }

    pub(crate) fn reserve_observation(
        &mut self,
        sequence: u64,
    ) -> Result<Observation<'_, RecallWait>, History> {
        self.requests.reserve_observation(sequence)
    }

    pub(super) fn initial(&self) -> Option<(Occupancy, Form)> {
        self.requests.initial
    }

    pub(super) fn observer(&self) -> Option<RecallWait> {
        self.requests.observer
    }

    pub(super) fn decision(&self) -> Option<Decision> {
        match self.requests.position.state {
            Record::Ready(decision) | Record::Closing(decision) => Some(decision),
            _ => None,
        }
    }

    fn return_position(&self, call: Occupancy) -> Option<Return> {
        if self.initial().is_some_and(|(original, _)| original == call) {
            Some(Return::Initial)
        } else if self
            .observer()
            .is_some_and(|observer| observer.call == call)
        {
            Some(Return::Observer)
        } else {
            None
        }
    }

    pub(super) fn owes_return(&self, call: Occupancy) -> bool {
        self.return_position(call).is_some()
    }

    pub(super) fn finish_return(&mut self, call: Occupancy) {
        self.requests
            .finish_return(self.return_position(call).expect("original return"));
    }

    pub(crate) fn owes_work(&self) -> bool {
        self.pending().is_some()
            || self.obligation().is_some()
            || self.initial().is_some()
            || self.observer().is_some()
    }

    pub(super) fn forget(&mut self, sequence: u64) -> Result<[u64; 3], History> {
        self.requests.forget(sequence)?;
        Ok([Tag::new(Transport::Ok, Phase::Forgotten).encode(), 0, 0])
    }

    pub(super) fn pending(&self) -> Option<(u64, Incoming)> {
        self.requests.pending()
    }

    pub(in crate::units) fn caller_withdrawn(&self) -> bool {
        self.requests.caller_withdrawn()
    }

    pub(in crate::units) fn obligation(&self) -> Option<Obligation> {
        self.requests.obligation()
    }

    pub(super) fn accept(&mut self, original: (u64, Incoming), obligation: Obligation) {
        self.requests.accept(original, obligation)
    }

    pub(in crate::units) fn settle(&mut self, original: Obligation, decision: Decision) {
        self.requests.settle(original, decision)
    }

    pub(super) fn admit(&self) -> Result<(), Rejection> {
        self.open.then_some(()).ok_or(Rejection::Closed)
    }

    pub(super) fn resolve(&mut self, original: (u64, Incoming), decision: Decision) {
        self.requests.resolve(original, decision)
    }
}

#[cfg(test)]
#[path = "../../../tests/units/request.rs"]
mod tests;
