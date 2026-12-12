use core::num::NonZeroU64;

use limen_treaty::{
    model::Handle,
    reply::{Guarantee, Phase, Tag},
    routing::{Identify, Kind},
    start::RouteDescription,
};

use crate::{
    Error,
    result::returned,
    transport::{Frame, Transport},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    Poll = 0,
    Wait = 1,
}

pub(crate) fn identify(
    transport: &mut impl Transport,
    description: &RouteDescription,
    inspect: bool,
) -> Result<Handle, Error> {
    let candidate = Identify {
        route: Handle::from_word(description.route).ok_or(Error::WrongRoute)?,
        receipt: Handle::from_word(description.receipt).ok_or(Error::WrongRoute)?,
        required_mask: if inspect { 7 } else { 1 },
        inspect,
    };
    if candidate.route == candidate.receipt || description.identity == [0, 0] {
        return Err(Error::WrongRoute);
    }
    let (tag, identity) =
        returned(transport.invoke(Frame::register(Kind::Recall, candidate.words())))?;
    if tag.phase != Phase::Unobserved || tag.guarantee != Guarantee::None {
        return Err(Error::Malformed);
    }
    if identity != description.identity {
        return Err(Error::WrongRoute);
    }
    Ok(candidate.receipt)
}

pub(crate) fn recall(receipt: u64, sequence: NonZeroU64, mode: Mode) -> Frame<'static> {
    Frame::register(
        Kind::Recall,
        [receipt, sequence.get(), mode as u64, 0, 0, 0],
    )
}

/// Status access never grants the ability to issue requests or forget results.
pub struct Observer<T> {
    transport: T,
    receipt: Handle,
}

impl<T: Transport> Observer<T> {
    pub fn new(mut transport: T, description: RouteDescription) -> Result<Self, Error> {
        let receipt = identify(&mut transport, &description, false)?;
        Ok(Self::from_receipt(transport, receipt))
    }

    /// Observe a separately delivered status Receipt with no Route. The
    /// issuer supplies the correlation with the original request. This
    /// constructor cannot verify a pair or attest a RouteId. Each Recall
    /// checks the actual binding, grant and ancestry at the Server.
    pub fn from_receipt(transport: T, receipt: Handle) -> Self {
        Self { transport, receipt }
    }

    pub fn recall(&mut self, sequence: NonZeroU64, mode: Mode) -> Result<Tag, Error> {
        let raw = self
            .transport
            .invoke(recall(self.receipt.word(), sequence, mode));
        // A status observer may not receive even a required output length.
        if raw[1..] != [0, 0] {
            return Err(Error::Malformed);
        }
        let (tag, _) = returned(raw)?;
        if tag.confirms_unpublished(Kind::Recall, [0, 0]) {
            return Ok(tag);
        }
        if !matches!(
            tag.phase,
            Phase::Received | Phase::Admitted | Phase::Rejected | Phase::Done | Phase::Failed
        ) {
            return Err(Error::Malformed);
        }
        Ok(tag)
    }
}
