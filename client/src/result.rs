use limen_treaty::{
    reply::{Guarantee, Phase, Tag, Transport},
    routing::Kind,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    WrongRoute,
    WrongState,
    Pending,
    Exhausted,
    /// Recall confirmed absence at the original sequence. Admission is checked anew.
    Unpublished,
    InspectionRejected(u64),
    InspectionFailed(u64),
    Malformed,
    Transport {
        tag: Tag,
        required: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision<R> {
    Received,
    Admitted,
    Rejected(u64),
    Failed(u64),
    Done(R),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reply<R> {
    pub guarantee: Guarantee,
    pub decision: Decision<R>,
}

pub(crate) fn returned([raw, a, b]: [u64; 3]) -> Result<(Tag, [u64; 2]), Error> {
    let tag = Tag::decode(raw).map_err(|_| Error::Malformed)?;
    transfer(tag, [a, b])
}

/// InspectRoute and the Register operations here request no guarantee.
/// Validate the interaction before the caller uses any publication evidence.
pub(crate) fn ordinary(kind: Kind, [raw, a, b]: [u64; 3]) -> Result<(Tag, [u64; 2]), Error> {
    let tag = Tag::decode(raw).map_err(|_| Error::Malformed)?;
    if tag.guarantee != Guarantee::None {
        return Err(Error::Malformed);
    }
    match (tag.transport, tag.phase) {
        (_, Phase::Unpublished) if tag.confirms_unpublished(kind, [a, b]) => (),
        (Transport::AlreadyPublished, Phase::Unobserved) if kind == Kind::Request => (),
        (Transport::AlreadyPublished, _) | (_, Phase::Forgotten | Phase::Unpublished) => {
            return Err(Error::Malformed);
        }
        (Transport::Ok, Phase::Unobserved) => return Err(Error::Malformed),
        (Transport::Ok | Transport::Interrupted, _) | (_, Phase::Unobserved) => (),
        (
            Transport::Address | Transport::Busy | Transport::OutputSize,
            Phase::Done | Phase::Failed | Phase::Rejected,
        ) => (),
        _ => return Err(Error::Malformed),
    }
    transfer(tag, [a, b])
}

fn transfer(tag: Tag, [a, b]: [u64; 2]) -> Result<(Tag, [u64; 2]), Error> {
    if tag.transport != Transport::Ok {
        // Never read a partially written buffer, even when Phase is Done.
        let required = (tag.transport == Transport::OutputSize && b == 0 && a != 0).then_some(a);
        if required.is_none() && [a, b] != [0, 0] {
            return Err(Error::Malformed);
        }
        return Err(Error::Transport { tag, required });
    }
    Ok((tag, [a, b]))
}

pub(crate) fn reason([code, detail]: [u64; 2]) -> Result<u64, Error> {
    // Neither of the initial two operations defines a local extension.
    if (1..=13).contains(&code) && detail == 0 {
        Ok(code)
    } else {
        Err(Error::Malformed)
    }
}

pub(crate) fn observe<R>(
    (tag, words): (Tag, [u64; 2]),
    decode: fn([u64; 2]) -> Option<R>,
) -> Result<Reply<R>, Error> {
    let decision = match tag.phase {
        Phase::Received if words == [0; 2] => Decision::Received,
        Phase::Admitted if words == [0; 2] => Decision::Admitted,
        Phase::Rejected => Decision::Rejected(reason(words)?),
        Phase::Failed => Decision::Failed(reason(words)?),
        Phase::Done => Decision::Done(decode(words).ok_or(Error::Malformed)?),
        _ => return Err(Error::Malformed),
    };
    Ok(Reply {
        guarantee: tag.guarantee,
        decision,
    })
}
