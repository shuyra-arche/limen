//! A fixed result in the original physical stack lease's prepaid metadata.
use super::{Resume, State, Units};
use crate::basis::{room::Occupancy, unit::Error};

/// Backends without native User entry do not pay for this metadata.
pub(super) const POSITIONS: usize = metal::processor::treaty::user::supported() as usize;

/// Only the transport shape survives on the continuation. The provider
/// has already chosen the status and encoded the complete payload.
#[derive(Clone, Copy)]
pub(crate) enum CallResult {
    Register([u64; 3]),
    Buffer8 { tag: u32, words: [u64; 1] },
    Buffer16 { tag: u32, words: [u64; 2] },
    Buffer40 { tag: u32, words: [u64; 5] },
}

#[derive(Clone, Copy)]
pub(super) enum Call {
    Parked(Occupancy),
    Returning(Occupancy, CallResult),
}

pub(crate) struct CallPark<'a> {
    slot: &'a mut Option<Call>,
    resume: &'a mut Option<Resume>,
    original: Occupancy,
}

impl CallPark<'_> {
    pub(crate) fn publish(self) {
        *self.slot = Some(Call::Parked(self.original));
        *self.resume = Some(Resume::Stack);
    }
}

pub(crate) struct CallRecipient<'a>(&'a mut Option<Call>, Occupancy);

impl CallRecipient<'_> {
    pub(crate) fn publish(self, result: CallResult) {
        *self.0 = Some(Call::Returning(self.1, result));
    }
}

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn call_park(&mut self, call: Occupancy) -> Result<CallPark<'_>, Error> {
        let State::Living(bound) = &mut self.record(call.unit())?.state else {
            return Err(Error::NotLive);
        };
        let slot = bound.material.stack.call()?;
        if slot.is_some() || !matches!(bound.material.resume, None | Some(Resume::Stack)) {
            return Err(Error::WaitResult);
        }
        Ok(CallPark {
            slot,
            resume: &mut bound.material.resume,
            original: call,
        })
    }

    pub(crate) fn call_recipient(&mut self, call: Occupancy) -> Result<CallRecipient<'_>, Error> {
        let State::Living(bound) = &mut self.record(call.unit())?.state else {
            return Err(Error::NotLive);
        };
        let slot = bound.material.stack.call()?;
        match slot {
            Some(Call::Parked(original)) if *original == call => Ok(CallRecipient(slot, call)),
            _ => Err(Error::WaitResult),
        }
    }

    pub(crate) fn take_call(&mut self, call: Occupancy) -> Result<CallResult, Error> {
        let State::Living(bound) = &mut self.record(call.unit())?.state else {
            return Err(Error::NotLive);
        };
        let slot = bound.material.stack.call()?;
        match *slot {
            Some(Call::Returning(original, result)) if original == call => {
                *slot = None;
                Ok(result)
            }
            _ => Err(Error::WaitResult),
        }
    }
}
