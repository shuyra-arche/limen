//! The native material prepays one independent intrinsic Exit intent.

use crate::basis::room::Occupancy;
#[cfg(limen_target)]
use crate::metal::processor::treaty::Continuation;

use super::{End, Error, State, Units};

pub(super) struct Intent {
    original: Occupancy,
    value: u64,
}

#[cfg(limen_target)]
pub(crate) struct ExitRecipient<'a>(&'a mut Option<Intent>);

#[cfg(limen_target)]
impl ExitRecipient<'_> {
    pub(crate) fn publish(self, original: Occupancy, value: u64) {
        *self.0 = Some(Intent { original, value });
    }
}

impl<Binding: 'static> Units<Binding> {
    /// Borrow the original live Unit's prepaid intent before changing Room.
    #[cfg(limen_target)]
    pub(crate) fn exit_recipient(
        &mut self,
        original: Occupancy,
    ) -> Result<(&'static Continuation, ExitRecipient<'_>), Error> {
        let State::Living(bound) = &mut self.record(original.unit())?.state else {
            return Err(Error::NotLive);
        };
        if bound.material.exit.is_some() {
            return Err(Error::Capacity);
        }
        Ok((
            bound.material.stack.context(),
            ExitRecipient(&mut bound.material.exit),
        ))
    }

    /// Settle the exact intent. An already selected cause remains the only
    /// End; otherwise this handoff selects Returned on the original Unit.
    pub(crate) fn handoff_exit(&mut self, original: Occupancy) -> Result<(), Error> {
        let state = &mut self.record(original.unit())?.state;
        let (material, living) = match state {
            State::Living(bound) => (&mut bound.material, true),
            State::Ending { execution, .. } => (&mut execution.material, false),
            _ => return Err(Error::Gone),
        };
        if material
            .exit
            .as_ref()
            .is_none_or(|intent| intent.original != original)
        {
            return Err(Error::Gone);
        }
        let intent = material.exit.take().expect("original Exit intent");
        if living {
            state
                .begin_end(End::Returned {
                    value: intent.value,
                })
                .expect("original live Unit");
        }
        Ok(())
    }
}
