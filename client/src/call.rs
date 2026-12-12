use core::{marker::PhantomData, num::NonZeroU64};

use limen_treaty::{
    reply::{Guarantee, Phase},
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
enum State {
    Unverified,
    Inspecting,
    ClosingInspection { matched: bool },
    WrongRoute,
    Ready,
    Pending,
    Resolved,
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
    /// Re-entering after an uncertain call only recalls or closes that request.
    pub fn open(&mut self) -> Result<(), Error> {
        match self.state {
            State::Ready => return Ok(()),
            State::WrongRoute => return Err(Error::WrongRoute),
            State::Exhausted => return Err(Error::Exhausted),
            State::Pending | State::Resolved => return Err(Error::WrongState),
            State::ClosingInspection { .. } => (),
            State::Unverified | State::Inspecting => self.inspect()?,
        }
        let State::ClosingInspection { matched } = self.state else {
            return Err(Error::WrongState);
        };
        self.close_result()?;
        if !matched {
            self.state = State::WrongRoute;
            return Err(Error::WrongRoute);
        }
        self.advance();
        if self.state == State::Exhausted {
            return Err(Error::Exhausted);
        }
        Ok(())
    }

    fn inspect(&mut self) -> Result<(), Error> {
        let route = &self.description;
        let mut output = [0; 5];
        let input = InspectRoute::INPUT.map(u64::to_le);
        let sequence = self.sequence.get();
        let frame = if self.state == State::Unverified {
            if route.contract != O::CONTRACT
                || (route.major, route.minor, route.class) != (1, 0, RouteClass::Business)
            {
                return Err(Error::WrongRoute);
            }
            pair::identify(&mut self.transport, route, true)?;
            self.state = State::Inspecting;
            Frame::inspect(route.route, sequence, &input, &mut output)
        } else {
            Frame::recall(route.receipt, sequence, &mut output)
        };
        let (tag, length) = result::returned(self.transport.invoke(frame))?;
        if tag.guarantee != Guarantee::None {
            return Err(Error::Malformed);
        }
        let matched = match (tag.phase, length) {
            (Phase::Done, [InspectRoute::OUTPUT_BYTES, 0]) => {
                let [low, high, contract, version, class] = output.map(u64::from_le);
                [low, high] == route.identity
                    && contract == route.contract
                    && version == (u64::from(route.major) << 16 | u64::from(route.minor))
                    && class == route.class as u64
            }
            (Phase::Rejected | Phase::Failed, [16, 0]) => {
                result::reason([u64::from_le(output[0]), u64::from_le(output[1])])?;
                false
            }
            (Phase::Received | Phase::Admitted, [0, 0]) => return Err(Error::Pending),
            _ => return Err(Error::Malformed),
        };
        self.state = State::ClosingInspection { matched };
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
        self.state = State::Pending;
        self.observe(frame)
    }

    pub fn recall(&mut self, mode: Mode) -> Result<Reply<O::Output>, Error> {
        if !matches!(self.state, State::Pending | State::Resolved) {
            return Err(Error::WrongState);
        }
        self.observe(pair::recall(self.description.receipt, self.sequence, mode))
    }

    fn observe(&mut self, frame: Frame<'_>) -> Result<Reply<O::Output>, Error> {
        let reply = result::observe(self.transport.invoke(frame), O::decode)?;
        if matches!(
            reply.decision,
            Decision::Done(_) | Decision::Rejected(_) | Decision::Failed(_)
        ) {
            self.state = State::Resolved;
        }
        Ok(reply)
    }

    /// Call after consuming the complete business result. Closing a result
    /// never cancels an operation or releases an independently held resource.
    pub fn forget(&mut self) -> Result<(), Error> {
        if self.state != State::Resolved {
            return Err(Error::WrongState);
        }
        self.close_result()?;
        self.advance();
        Ok(())
    }

    fn close_result(&mut self) -> Result<(), Error> {
        let frame = Frame::register(
            Kind::Forget,
            [self.description.receipt, self.sequence.get(), 0, 0, 0, 0],
        );
        let (tag, words) = result::returned(self.transport.invoke(frame))?;
        if tag.phase != Phase::Forgotten || tag.guarantee != Guarantee::None || words != [0; 2] {
            return Err(Error::Malformed);
        }
        Ok(())
    }

    fn advance(&mut self) {
        if let Some(next) = self.sequence.checked_add(1) {
            self.sequence = next;
            self.state = State::Ready;
        } else {
            self.state = State::Exhausted;
        }
    }
}
