//! A fixed result in the original physical stack lease's prepaid metadata.
use super::{Continuation, Resume, Units};
use crate::basis::{
    room::{Occupancy, PreparedLeave},
    unit::Error,
};

/// Backends without native User entry do not pay for this metadata.
pub(super) const POSITIONS: usize = metal::processor::treaty::user::supported() as usize;

/// Only the transport shape survives on the continuation. The provider
/// has already chosen the status and encoded the complete payload.
#[derive(Clone, Copy)]
pub(crate) enum CallResult {
    Register([u64; 3]),
    Buffer(ReturnBuffer),
}

/// Prepaid continuation capacity, in words. Length is checked at construction.
pub(crate) const RETURN_WORDS: usize = 7 + crate::basis::copy::INLINE_BYTES.div_ceil(8);

#[derive(Clone, Copy)]
pub(crate) struct ReturnBuffer {
    pub(crate) tag: limen_treaty::reply::Tag,
    length: u8,
    words: [u64; RETURN_WORDS],
}

impl CallResult {
    pub(crate) fn body(tag: limen_treaty::reply::Tag, input: &[u64]) -> Self {
        let mut words = [0; RETURN_WORDS];
        words[..input.len()].copy_from_slice(input);
        Self::Buffer(ReturnBuffer {
            tag,
            length: input.len() as u8,
            words,
        })
    }
    pub(crate) fn buffer<const N: usize>(tag: limen_treaty::reply::Tag, input: [u64; N]) -> Self {
        const { assert!(N > 0 && N <= RETURN_WORDS && N <= u8::MAX as usize) };
        let mut words = [0; RETURN_WORDS];
        words[..N].copy_from_slice(&input);
        Self::Buffer(ReturnBuffer {
            tag,
            length: N as u8,
            words,
        })
    }
}

impl ReturnBuffer {
    pub(crate) fn words(&self) -> &[u64] {
        &self.words[..usize::from(self.length)]
    }
}

#[derive(Clone, Copy)]
pub(super) enum Call {
    Parked(Occupancy),
    Returning(Occupancy, CallResult),
}

pub(crate) struct CallRecipient<'a>(&'a mut Option<Call>, Occupancy);

impl CallRecipient<'_> {
    pub(crate) fn publish(self, result: CallResult) {
        *self.0 = Some(Call::Returning(self.1, result));
    }
}

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn prepare_call(
        &mut self,
        call: Occupancy,
    ) -> Result<PreparedLeave<impl FnOnce(Occupancy) -> &'static Continuation + '_>, Error> {
        let (_, material) = self.unit(call.unit())?.living()?;
        let context = material.stack.context();
        let slot = material.stack.call()?;
        let resume = &mut material.resume;
        if slot.is_some() || !matches!(resume, None | Some(Resume::Stack)) {
            return Err(Error::CallState);
        }
        Ok(PreparedLeave::call(
            super::LeaveSeal(()),
            call,
            move |call| {
                *slot = Some(Call::Parked(call));
                *resume = Some(Resume::Stack);
                context
            },
        ))
    }

    pub(crate) fn call_recipient(&mut self, call: Occupancy) -> Result<CallRecipient<'_>, Error> {
        let (_, material) = self.unit(call.unit())?.living()?;
        let slot = material.stack.call()?;
        match slot {
            Some(Call::Parked(original)) if *original == call => Ok(CallRecipient(slot, call)),
            _ => Err(Error::CallState),
        }
    }

    pub(crate) fn take_call(&mut self, call: Occupancy) -> Result<CallResult, Error> {
        let (_, material) = self.unit(call.unit())?.living()?;
        let slot = material.stack.call()?;
        match *slot {
            Some(Call::Returning(original, result)) if original == call => {
                *slot = None;
                Ok(result)
            }
            _ => Err(Error::CallState),
        }
    }
}
