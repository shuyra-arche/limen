//! The receive index carries the original receipt and exported words.
//! Only the receiving Cage holds the result and any installed capabilities.
use super::{Provider, capture::Terms, history::Original};
use crate::{
    basis::{
        cage::{BindingRef, CopyDelivery, InitialReceive, LocalReceive},
        copy,
        pend::role::Limit,
        unit::{ExecutionBindingId, RETURN_WORDS},
    },
    units::request::{Decision, Rejection, reject_cage},
    utils::sync::treaty::TurnAccess,
};
use limen_treaty::units::delivery::{Identity, RequestKey};

#[derive(Clone, Copy)]
pub(crate) struct Body {
    words: [u64; RETURN_WORDS],
    length: u8,
}
impl Body {
    pub(super) fn new(words: &[u64]) -> Self {
        let mut result = Self {
            words: [0; RETURN_WORDS],
            length: words.len() as u8,
        };
        result.words[..words.len()].copy_from_slice(words);
        result
    }
    pub(crate) fn words(&self) -> &[u64] {
        &self.words[..self.length as usize]
    }
    fn message(
        message: Identity,
        producer: Identity,
        length: usize,
        bytes: Option<&[u8]>,
        handles: [u64; 2],
    ) -> Self {
        let count = if bytes.is_some() {
            length.div_ceil(8)
        } else {
            2
        };
        let mut result = Self::new(&[
            2,
            ((5 + count) * 8) as u64,
            message[0],
            message[1],
            producer[0],
            producer[1],
            length as u64,
        ]);
        if let Some(bytes) = bytes {
            for (word, slice) in result.words[7..].iter_mut().zip(bytes.chunks(8)) {
                let mut block = [0; 8];
                block[..slice.len()].copy_from_slice(slice);
                *word = u64::from_le_bytes(block);
            }
        } else {
            result.words[7..9].copy_from_slice(&handles)
        }
        result.length = (7 + count) as u8;
        result
    }
}

#[derive(Clone, Copy)]
pub(super) enum Destination {
    Open(InitialReceive, RequestKey),
    Grant(LocalReceive, Limit),
    Copy(CopyDelivery),
}
impl Destination {
    pub fn receive(self) -> LocalReceive {
        match self {
            Self::Open(r, _) => r.into(),
            Self::Grant(r, _) => r,
            Self::Copy(d) => d.identity(),
        }
    }
}
#[derive(Clone, Copy, Default)]
pub(super) struct Exports {
    pub message: Identity,
    pub producer: Identity,
    pub handles: [u64; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Entry {
    key: u64,
    pub binding: BindingRef,
    pub destination: Destination,
    reservation: RequestKey,
    // Either side may forget first. Preserve the authenticated request and
    // originating binding by value after sender-side retirement.
    delivered: Option<(RequestKey, ExecutionBindingId, Exports)>,
}
impl Entry {
    pub(super) fn original(&self, request: RequestKey, binding: ExecutionBindingId) -> Original {
        Original {
            key: self.key,
            request,
            binding,
            receive: self.destination.receive(),
        }
    }
}
pub(super) struct Table<const R: usize> {
    last: u64,
    entries: [Option<Entry>; R],
    cursor: usize,
}
impl<const R: usize> Table<R> {
    pub const fn new() -> Self {
        Self {
            last: 0,
            entries: [None; R],
            cursor: 0,
        }
    }
    pub fn get(&self, key: u64) -> Result<(usize, Entry), Rejection> {
        self.entries
            .iter()
            .enumerate()
            .find_map(|(slot, e)| {
                let entry = e.as_ref()?;
                (entry.key == key).then(|| (slot, *entry))
            })
            .ok_or(Rejection::Stale)
    }
    pub fn publish(&mut self, slot: usize, original: Original, exports: Exports) {
        let entry = self.entries[slot].as_mut().expect("preflighted receive");
        assert_eq!(entry.key, original.key);
        assert!(entry.destination.receive() == original.receive);
        assert!(entry.delivered.is_none());
        entry.delivered = Some((original.request, original.binding, exports));
    }
}

pub(super) fn reject_copy(e: copy::Error) -> Rejection {
    match e {
        copy::Error::Busy => Rejection::Busy,
        copy::Error::Capacity => Rejection::Capacity,
        copy::Error::Cage(e) => reject_cage(e),
        copy::Error::Pend(e) => crate::units::request::reject_pend(e),
        copy::Error::Rights | copy::Error::Scope => Rejection::Denied,
        copy::Error::Shutting => Rejection::Closed,
        _ => Rejection::Stale,
    }
}

impl<const N: usize, const R: usize, const H: usize> Provider<N, R, H> {
    pub(super) fn reserve(
        &self,
        held: &mut TurnAccess<'_>,
        binding: BindingRef,
        terms: Terms,
        request: RequestKey,
    ) -> Result<Decision, Rejection> {
        let table = held.access(&self.receives).unwrap();
        if table
            .entries
            .iter()
            .flatten()
            .any(|e| e.reservation == request)
        {
            return Err(Rejection::Stale);
        }
        let index = table
            .entries
            .iter()
            .position(Option::is_none)
            .ok_or(Rejection::Capacity)?;
        let key = table.last.checked_add(1).ok_or(Rejection::Capacity)?;
        let destination = match terms {
            Terms::Open(contract, request) => {
                self.check_open(contract, request)?;
                Destination::Open(
                    self.owner
                        .reserve_pair(held, binding)
                        .map_err(reject_cage)?,
                    request,
                )
            }
            Terms::Grant(id, modes, limit) => {
                let subject = self.subject.as_ref().ok_or(Rejection::Unsupported)?;
                if subject.identity != id || subject.class != limit.class() {
                    return Err(Rejection::Denied);
                }
                Destination::Grant(
                    self.owner
                        .reserve_bound(held, binding, modes)
                        .map_err(reject_cage)?,
                    limit,
                )
            }
            Terms::Bytes(id, maximum) | Terms::Payload(id, maximum) => {
                let source = self.messages.as_ref().ok_or(Rejection::Unsupported)?;
                if source.identity != id {
                    return Err(Rejection::Denied);
                }
                source
                    .queue
                    .check_maximum(held, source.id, maximum)
                    .map_err(reject_copy)?;
                Destination::Copy(
                    self.owner
                        .reserve_copy_bound(
                            held,
                            binding,
                            source.id,
                            maximum,
                            matches!(terms, Terms::Bytes(..)),
                        )
                        .map_err(reject_cage)?,
                )
            }
        };
        let table = held.access(&self.receives).unwrap();
        table.entries[index] = Some(Entry {
            key,
            binding,
            destination,
            reservation: request,
            delivered: None,
        });
        table.last = key;
        Ok(Decision::Word(key))
    }
    pub(super) fn receipt(
        &self,
        held: &mut TurnAccess<'_>,
        binding: BindingRef,
        command: super::Command,
    ) -> Result<Decision, Rejection> {
        use super::Command::*;
        let key = match command {
            InspectReceive(a) | ForgetReceive(a) | Cancel(a) => a.key,
            _ => return Err(Rejection::Denied),
        };
        let table = held.access(&self.receives).unwrap();
        let (slot, entry) = table.get(key)?;
        if binding != entry.binding {
            return Err(Rejection::Denied);
        }
        let id = entry.destination.receive();
        match command {
            Cancel(_) => {
                return Ok(Decision::Word(
                    match self
                        .owner
                        .cancel_bound(held, binding, id)
                        .map_err(reject_cage)?
                    {
                        crate::basis::cage::Cancel::Delivered => 2,
                        crate::basis::cage::Cancel::Cancelled => 3,
                    },
                ));
            }
            ForgetReceive(_) => {
                self.owner
                    .forget_bound(held, binding, id)
                    .map_err(reject_cage)?;
                held.access(&self.receives).unwrap().entries[slot] = None;
                return Ok(Decision::Done);
            }
            _ => (),
        }

        Ok(Decision::Body(
            match self
                .owner
                .terminal_bound(held, binding, id)
                .map_err(reject_cage)?
            {
                None => Body::new(&[1, 0]),
                Some(crate::basis::cage::Cancel::Cancelled) => Body::new(&[3, 0]),
                Some(crate::basis::cage::Cancel::Delivered) => {
                    let (request, _, exports) = entry.delivered.ok_or(Rejection::Stale)?;
                    match entry.destination {
                        Destination::Open(_, expected) if expected != request => {
                            return Err(Rejection::Stale);
                        }
                        Destination::Open(..) => {
                            Body::new(&[2, 24, 2, exports.handles[0], exports.handles[1]])
                        }
                        Destination::Grant(..) => Body::new(&[2, 8, exports.handles[0]]),
                        Destination::Copy(copy) => {
                            let (length, bytes, _) =
                                copy.read_bound(held, binding).map_err(reject_cage)?;
                            Body::message(
                                exports.message,
                                exports.producer,
                                length,
                                bytes.as_ref().map(|b| b.as_slice()),
                                exports.handles,
                            )
                        }
                    }
                }
            },
        ))
    }
    /// Retire one abandoned receipt and its index together. The Cage may
    /// already have retired that exact receipt. Delivery remains independent.
    pub fn advance_receives(&self) -> Result<bool, crate::basis::cage::Error> {
        use crate::utils::sync::treaty::{TurnMode, TurnWorkspace};
        let mut work = TurnWorkspace::<2>::new();
        let mut plan = work.plan();
        self.owner.plan(&mut plan);
        plan.include(&self.receives);
        plan.acquire(TurnMode::Slow, |held| {
            let table = held.access(&self.receives).unwrap();
            let slot = table.cursor;
            table.cursor = (slot + 1) % R;
            let Some(entry) = table.entries[slot] else {
                return Ok(false);
            };
            use crate::basis::cage::Error;
            match self
                .owner
                .retire_bound_receive(held, entry.destination.receive())
            {
                Ok(true) | Err(Error::Gone | Error::StaleReceive) => {
                    held.access(&self.receives).unwrap().entries[slot] = None;
                    Ok(true)
                }
                Err(e) => Err(e),
                Ok(false) => Ok(false),
            }
        })?
    }
}
