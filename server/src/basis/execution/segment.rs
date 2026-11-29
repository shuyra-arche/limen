//! Unit-owned native segment material and its cooperative handoff.

use crate::{
    basis::unit::UnitId,
    metal::processor::treaty::{self, extension::Supply},
};

use super::{Current, Entry, Error, Execution, KernelBinding, Queue};

impl Execution {
    /// Construct a fixed-local ordinary Unit with one exclusive native
    /// component supply. The supply is returned on failure or settled End.
    ///
    /// # Safety
    /// The entry satisfies `create`. The original native segment, material
    /// and described hardware stay valid. The Unit may not use the
    /// abandoning stop path. Recoverable entry requires its supplied
    /// exact native span.
    pub unsafe fn create_segment(
        &self,
        entry: Entry,
        supply: &'static Supply,
    ) -> Result<UnitId, Error> {
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        if !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Unsupported);
        }
        let lease = supply.claim(processor).map_err(|error| match error {
            treaty::extension::ClaimError::Busy => Error::Busy,
            treaty::extension::ClaimError::Processor => Error::Unsupported,
        })?;
        self.publish_unit(KernelBinding {
            entry,
            affinity: Some(processor),
            queue: Queue::Ordinary,
            nest: None,
            span: None,
            extension: Some(lease),
        })
    }
}

impl Current {
    /// Execute the native segment supplied at this Unit's creation. The
    /// resident material remains owned by its exact Unit across Yield.
    ///
    /// # Safety
    /// The native body satisfies NativeSegment, including the admitted
    /// interrupt window, original controls and no unwinding/abandonment.
    pub unsafe fn run_segment(&mut self) -> Result<usize, Error> {
        if self.fund.is_some() || !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Unsupported);
        }
        let occupancy = self.occupancy()?;
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        let supply = self.execution.with_unit_room(|units, room| {
            let (binding, _) = units.live(self.unit)?;
            if binding.affinity != Some(processor) {
                return Err(Error::Unsupported);
            }
            room.check_unfunded(occupancy)?;
            Ok(binding
                .extension
                .as_ref()
                .ok_or(Error::Unsupported)?
                .supply())
        })?;
        let terminal = self.execution.terminal;
        let mut original = occupancy;
        // The lease remains in the original Live/Ending Unit record. Only
        // this actual occupancy may enter its resident native material.
        unsafe {
            supply.run(&mut || {
                // Every admitted group is closed before entering Rust.
                if self.occupancy() != Ok(original)
                    || treaty::try_current_processor() != Some(processor)
                {
                    terminal.reject(format_args!("FAIL Limen native segment owner\n"));
                }
                if let Err(error) = self.yield_now() {
                    terminal.reject(format_args!("FAIL Limen native segment yield {error:?}\n"));
                }
                let resumed = self.occupancy();
                match resumed {
                    Ok(next)
                        if next != original
                            && treaty::try_current_processor() == Some(processor)
                            && treaty::cooperative_ready()
                            && treaty::can_switch() =>
                    {
                        original = next;
                    }
                    _ => terminal.reject(format_args!("FAIL Limen native segment resume\n")),
                }
            })
        }
        .ok_or(Error::Unsupported)
    }
}
