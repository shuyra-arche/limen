use limen_treaty::reply::{Guarantee, Phase, Tag, Transport};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    WrongRoute,
    WrongState,
    Pending,
    Exhausted,
    Malformed,
    Transport { tag: Tag, required: Option<u64> },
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
    if tag.transport != Transport::Ok {
        // Never read a partially written buffer, even when Phase is Done.
        let required = (tag.transport == Transport::OutputSize && b == 0 && a != 0).then_some(a);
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
    raw: [u64; 3],
    decode: fn([u64; 2]) -> Option<R>,
) -> Result<Reply<R>, Error> {
    let (tag, words) = returned(raw)?;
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
