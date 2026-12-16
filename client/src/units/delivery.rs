//! Retain the exact request key across lost output and Recall.
//! Input is the complete native-word Buffer (including operation and flags).
use crate::{Client, Error, Reply, transport::Transport};
use core::num::NonZeroU64;
use limen_treaty::{
    start::RouteDescription,
    units::delivery::{CAGE, COPY, Call, Disposition, MAX_INPUT_WORDS, OPEN, Receipt, RequestKey},
};

pub type Cage<T> = Delivery<T, CAGE>;
pub type CopyService<T> = Delivery<T, COPY>;

pub struct Delivery<T, const C: u64> {
    client: Client<T, ()>,
    identity: [u64; 2],
    operation: u64,
}

impl<T: Transport, const C: u64> Delivery<T, C> {
    pub fn new(transport: T, description: RouteDescription, next: NonZeroU64) -> Self {
        Self {
            identity: description.identity,
            client: Client::new(transport, description, next),
            operation: 0,
        }
    }
    pub fn open(&mut self) -> Result<(), Error> {
        if !matches!(C, CAGE | COPY) {
            return Err(Error::WrongRoute);
        }
        self.client.open_for(C)
    }
    pub fn key(&self) -> Option<RequestKey> {
        self.client.sequence().map(|sequence| RequestKey {
            route: self.identity,
            sequence: sequence.get(),
        })
    }
    /// Done carries the number of initialized output words. A local error
    /// never permits reissuing a possibly published operation.
    pub fn request(&mut self, words: &[u64], output: &mut [u64]) -> Result<Reply<usize>, Error> {
        Call::capture(C, words).map_err(|_| Error::Malformed)?;
        let mut input = [0; MAX_INPUT_WORDS];
        let encoded = input.get_mut(..words.len()).ok_or(Error::Malformed)?;
        for (dst, w) in encoded.iter_mut().zip(words) {
            *dst = w.to_le()
        }
        let op = words[0];
        let result = self
            .client
            .exchange(Some(encoded), output, |body| Self::valid(op, body));
        if !matches!(result, Err(Error::WrongState | Error::Exhausted)) {
            self.operation = op
        }
        result
    }
    pub fn recall(&mut self, output: &mut [u64]) -> Result<Reply<usize>, Error> {
        let op = self.operation;
        self.client
            .exchange(None, output, |body| Self::valid(op, body))
    }
    pub fn forget(&mut self) -> Result<(), Error> {
        self.client.forget()
    }
    fn valid(op: u64, body: &[u64]) -> bool {
        match (C, op, body) {
            (CAGE | COPY, OPEN, [lo, hi]) => [*lo, *hi] != [0, 0],
            (CAGE, 1, [key]) => *key != 0,
            (CAGE, 2, [1])
            | (COPY, 5, [1])
            | (CAGE, 3, [2 | 3])
            | (CAGE, 7 | 9, [])
            | (COPY, 7, []) => true,
            (CAGE, 6, _) => Receipt::decode(body).is_ok(),
            (CAGE, 8, _) | (COPY, 6, _) => Disposition::decode(C, body).is_ok(),
            _ => false,
        }
    }
}
