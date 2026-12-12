use core::{marker::PhantomData, num::NonZeroU64};

use limen_treaty::{
    reply::{Guarantee, Phase, Tag, Transport as Status},
    routing::{InspectRoute, Kind},
    start::{RouteClass, RouteDescription},
};

use crate::{
    Decision, Error, Mode, Reply, pair, result,
    transport::{Frame, Transport},
};

/// A Register operation of a version 1.0 business contract.
pub trait Operation {
    type Output;
    const CONTRACT: u64;

    fn register(self) -> [u64; 4];
    fn decode(words: [u64; 2]) -> Option<Self::Output>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Publication {
    Uncertain,
    Published,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Inspection {
    Matched,
    Mismatch,
    Rejected(u64),
    Failed(u64),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum State {
    Unverified,
    Inspecting(Publication),
    ClosingInspection(Inspection),
    WrongRoute,
    Ready,
    Requesting(Publication),
    Resolved,
    Closing,
    Exhausted,
}

/// A single publisher and its own receipt. Neither token can be replaced.
/// Start describes a candidate only. Call `open` before issuing business work.
pub struct Client<T, O> {
    transport: T,
    description: RouteDescription,
    sequence: NonZeroU64,
    state: State,
    operation: PhantomData<O>,
}

impl<T: Transport, O: Operation> Client<T, O> {
    pub fn new(transport: T, description: RouteDescription, next: NonZeroU64) -> Self {
        Self {
            transport,
            description,
            sequence: next,
            state: State::Unverified,
            operation: PhantomData,
        }
    }

    /// The current retained sequence, or the next available one when idle.
    pub fn sequence(&self) -> Option<NonZeroU64> {
        (self.state != State::Exhausted).then_some(self.sequence)
    }

    /// Verify both tokens, then inspect and close the description request.
    /// Re-entering recovers the original attempt until absence or closure
    /// is confirmed. A rejected inspection consumes its sequence too.
    pub fn open(&mut self) -> Result<(), Error> {
        match self.state {
            State::Ready => return Ok(()),
            State::WrongRoute => return Err(Error::WrongRoute),
            State::Exhausted => return Err(Error::Exhausted),
            State::Requesting(_) | State::Resolved | State::Closing => {
                return Err(Error::WrongState);
            }
            State::ClosingInspection(_) => (),
            State::Unverified | State::Inspecting(_) => self.inspect()?,
        }
        let State::ClosingInspection(outcome) = self.state else {
            return Err(Error::WrongState);
        };
        self.close_result()?;
        match outcome {
            Inspection::Mismatch => {
                self.advance(State::WrongRoute);
                return Err(Error::WrongRoute);
            }
            Inspection::Rejected(reason) => {
                self.advance(State::Unverified);
                return Err(Error::InspectionRejected(reason));
            }
            Inspection::Failed(reason) => {
                self.advance(State::Unverified);
                return Err(Error::InspectionFailed(reason));
            }
            Inspection::Matched => self.advance(State::Ready),
        }
        if self.state == State::Exhausted {
            return Err(Error::Exhausted);
        }
        Ok(())
    }

    fn inspect(&mut self) -> Result<(), Error> {
        let route = self.description;
        let mut output = [0; 5];
        let input = InspectRoute::INPUT.map(u64::to_le);
        let sequence = self.sequence.get();
        let frame = if self.state == State::Unverified {
            if route.contract != O::CONTRACT
                || (route.major, route.minor, route.class) != (1, 0, RouteClass::Business)
            {
                return Err(Error::WrongRoute);
            }
            pair::identify(&mut self.transport, &route, true)?;
            self.state = State::Inspecting(Publication::Uncertain);
            Frame::inspect(route.route, sequence, &input, &mut output)
        } else {
            Frame::recall(route.receipt, sequence, &mut output)
        };
        let (tag, length) = self.receive(frame)?;
        let outcome = match (tag.phase, length) {
            (Phase::Done, [InspectRoute::OUTPUT_BYTES, 0]) => {
                let [low, high, contract, version, class] = output.map(u64::from_le);
                if [low, high] == route.identity
                    && contract == route.contract
                    && version == (u64::from(route.major) << 16 | u64::from(route.minor))
                    && class == route.class as u64
                {
                    Inspection::Matched
                } else {
                    Inspection::Mismatch
                }
            }
            (Phase::Rejected | Phase::Failed, [16, 0]) => {
                let reason = result::reason([u64::from_le(output[0]), u64::from_le(output[1])])?;
                if tag.phase == Phase::Rejected {
                    Inspection::Rejected(reason)
                } else {
                    Inspection::Failed(reason)
                }
            }
            (Phase::Received | Phase::Admitted, [0, 0]) => {
                self.state = State::Inspecting(Publication::Published);
                return Err(Error::Pending);
            }
            _ => return Err(Error::Malformed),
        };
        self.state = State::ClosingInspection(outcome);
        Ok(())
    }

    /// Reserve this sequence locally before entering the transport. A lost
    /// response must never allow a second Request to replace the original.
    pub fn request(&mut self, op: O) -> Result<Reply<O::Output>, Error> {
        match self.state {
            State::Ready => (),
            State::Exhausted => return Err(Error::Exhausted),
            _ => return Err(Error::WrongState),
        }
        let [operation, a, b, c] = op.register();
        let frame = Frame::register(
            Kind::Request,
            [
                self.description.route,
                self.sequence.get(),
                operation,
                a,
                b,
                c,
            ],
        );
        self.state = State::Requesting(Publication::Uncertain);
        self.observe(frame)
    }

    pub fn recall(&mut self, mode: Mode) -> Result<Reply<O::Output>, Error> {
        if !matches!(self.state, State::Requesting(_) | State::Resolved) {
            return Err(Error::WrongState);
        }
        self.observe(pair::recall(self.description.receipt, self.sequence, mode))
    }

    // InspectRoute and business work use the same publication evidence.
    // Never downgrade a known publication, even after a failed body decode.
    fn receive(&mut self, frame: Frame<'_>) -> Result<(Tag, [u64; 2]), Error> {
        let kind = frame.selector().kind();
        let result = result::ordinary(kind, self.transport.invoke(frame));
        let tag = match result {
            Ok((tag, _)) | Err(Error::Transport { tag, .. }) => tag,
            Err(error) => return Err(error),
        };
        if tag.phase == Phase::Unpublished {
            self.state = match self.state {
                State::Inspecting(Publication::Uncertain) => State::Unverified,
                State::Requesting(Publication::Uncertain) => State::Ready,
                _ => return Err(Error::Malformed),
            };
            // Request retains its original refusal. Recall has no business
            // decision to return when the sequence was never published.
            return if kind == Kind::Recall {
                Err(Error::Unpublished)
            } else {
                result
            };
        }
        if self.state == State::Resolved && matches!(tag.phase, Phase::Received | Phase::Admitted) {
            return Err(Error::Malformed);
        }
        // Successful replies still need a service body check. A validated
        // transfer error can prove publication without delivering the body.
        if result.is_err()
            && (tag.phase != Phase::Unobserved
                || matches!(
                    tag.transport,
                    Status::AlreadyPublished | Status::Interrupted | Status::Expired
                ))
            && let State::Inspecting(publication) | State::Requesting(publication) = &mut self.state
        {
            *publication = Publication::Published;
        }
        result
    }

    fn observe(&mut self, frame: Frame<'_>) -> Result<Reply<O::Output>, Error> {
        let reply = result::observe(self.receive(frame)?, O::decode)?;
        self.state = match reply.decision {
            Decision::Done(_) | Decision::Rejected(_) | Decision::Failed(_) => State::Resolved,
            Decision::Received | Decision::Admitted => State::Requesting(Publication::Published),
        };
        Ok(reply)
    }

    /// Call after consuming the complete business result. Closing a result
    /// never cancels an operation or releases an independently held resource.
    pub fn forget(&mut self) -> Result<(), Error> {
        if !matches!(self.state, State::Resolved | State::Closing) {
            return Err(Error::WrongState);
        }
        self.state = State::Closing;
        self.close_result()?;
        self.advance(State::Ready);
        Ok(())
    }

    fn close_result(&mut self) -> Result<(), Error> {
        let frame = Frame::register(
            Kind::Forget,
            [self.description.receipt, self.sequence.get(), 0, 0, 0, 0],
        );
        let [raw, a, b] = self.transport.invoke(frame);
        let tag = Tag::decode(raw).map_err(|_| Error::Malformed)?;
        if tag.guarantee != Guarantee::None || [a, b] != [0, 0] {
            return Err(Error::Malformed);
        }
        match (tag.transport, tag.phase) {
            // Only a closer with a previously consumed terminal decision
            // can use Expired as evidence that retention has ended.
            (Status::Ok, Phase::Forgotten) | (Status::Expired, Phase::Unobserved) => Ok(()),
            (Status::Ok, _) => Err(Error::Malformed),
            (_, Phase::Unobserved) => Err(Error::Transport {
                tag,
                required: None,
            }),
            _ => Err(Error::Malformed),
        }
    }

    fn advance(&mut self, state: State) {
        if let Some(next) = self.sequence.checked_add(1) {
            self.sequence = next;
            self.state = state;
        } else {
            self.state = State::Exhausted;
        }
    }
}
