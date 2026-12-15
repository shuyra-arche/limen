//! The native material prepays one independent intrinsic Exit intent.

use crate::basis::room::{Occupancy, PreparedLeave};
use metal::processor::treaty::Continuation;

use super::{End, Error, Execution, Phase, Units};

// A profile without native User entry has no intrinsic Exit supplier.
// Do not grow its ordinary Unit material for an unreachable request.
pub(super) const POSITIONS: usize = metal::processor::treaty::user::supported() as usize;

pub(super) struct Intent {
    original: Occupancy,
    value: u64,
}

impl<Binding: 'static> Units<Binding> {
    pub(crate) fn prepare_exit(
        &mut self,
        original: Occupancy,
        value: u64,
    ) -> Result<PreparedLeave<impl FnOnce(Occupancy) -> &'static Continuation + '_>, Error> {
        let (_, material) = self.unit(original.unit())?.living()?;
        let slot = material.exit.first_mut().ok_or(Error::Capacity)?;
        if slot.is_some() {
            return Err(Error::Capacity);
        }
        let context = material.stack.context();
        Ok(PreparedLeave::exit(
            super::LeaveSeal(()),
            original,
            move |original| {
                *slot = Some(Intent { original, value });
                context
            },
        ))
    }

    /// Settle the exact intent. An already selected cause remains the only
    /// End; otherwise this handoff selects Returned on the original Unit.
    pub(crate) fn handoff_exit(&mut self, original: Occupancy) -> Result<(), Error> {
        let unit = self.unit(original.unit())?;
        let Execution::Held {
            material, phase, ..
        } = &mut unit.execution
        else {
            return Err(Error::Gone);
        };
        let slot = material.exit.first_mut().ok_or(Error::Gone)?;
        if slot
            .as_ref()
            .is_none_or(|intent| intent.original != original)
        {
            return Err(Error::Gone);
        }
        let intent = slot.take().expect("original Exit intent");
        if matches!(phase, Phase::Living) {
            unit.begin_end(End::Returned {
                value: intent.value,
            })
            .expect("original live Unit");
        }
        Ok(())
    }
}
