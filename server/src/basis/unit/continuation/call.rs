//! One fixed-size result position in the original Unit.
use super::{Resume, Units};
use crate::basis::{room::Occupancy, unit::Error};

#[derive(Clone, Copy)]
pub(super) enum Call {
    Parked(Occupancy),
    Returning(Occupancy, [u64; 3]),
}

pub(crate) struct CallPark<'a>(&'a mut Option<Resume>, Occupancy);

impl CallPark<'_> {
    pub(crate) fn publish(self) {
        *self.0 = Some(Resume::Call(Call::Parked(self.1)));
    }
}

pub(crate) struct CallRecipient<'a>(&'a mut Option<Resume>, Occupancy);

impl CallRecipient<'_> {
    pub(crate) fn publish(self, words: [u64; 3]) {
        *self.0 = Some(Resume::Call(Call::Returning(self.1, words)));
    }
}

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn call_park(&mut self, call: Occupancy) -> Result<CallPark<'_>, Error> {
        let resume = self.resume(call.unit())?;
        match resume {
            None | Some(Resume::Stack) => Ok(CallPark(resume, call)),
            _ => Err(Error::WaitResult),
        }
    }

    pub(crate) fn call_recipient(&mut self, call: Occupancy) -> Result<CallRecipient<'_>, Error> {
        let resume = self.resume(call.unit())?;
        match resume {
            Some(Resume::Call(Call::Parked(original))) if *original == call => {
                Ok(CallRecipient(resume, call))
            }
            _ => Err(Error::WaitResult),
        }
    }

    pub(crate) fn take_call(&mut self, call: Occupancy) -> Result<[u64; 3], Error> {
        let resume = self.resume(call.unit())?;
        match *resume {
            Some(Resume::Call(Call::Returning(original, words))) if original == call => {
                *resume = Some(Resume::Stack);
                Ok(words)
            }
            _ => Err(Error::WaitResult),
        }
    }
}
