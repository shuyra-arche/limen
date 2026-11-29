//! Actual Unit admission and cooperative handoff of a native segment.

use crate::metal::processor::treaty::{
    self,
    extension::{NativeSegment, Preservation},
};

use super::{Current, Error};

impl Current {
    /// Run a native segment with a separate, exclusively borrowed component
    /// image. Its native pause settles the component before entering the
    /// ordinary Unit yield and restores it only under a new exact occupancy.
    ///
    /// # Safety
    /// The segment's native body and material satisfy NativeSegment. This
    /// fixed-local, unfunded path must keep ordinary interrupts masked
    /// throughout native execution and must not unwind or abandon the
    /// borrowed continuation. Its image stays live until the body returns.
    pub unsafe fn run_segment(
        &mut self,
        segment: &mut impl NativeSegment,
    ) -> Result<(usize, Preservation), Error> {
        if self.fund.is_some() || !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Unsupported);
        }
        let occupancy = self.occupancy()?;
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        if segment.processor() != processor {
            return Err(Error::Unsupported);
        }
        self.execution.with_unit_room(|units, room| {
            let (binding, _) = units.live(self.unit)?;
            if binding.affinity != Some(processor) {
                return Err(Error::Unsupported);
            }
            room.check_unfunded(occupancy)?;
            Ok(())
        })?;
        let terminal = self.execution.terminal;
        let mut original = occupancy;
        unsafe {
            segment.run(|_| {
                // The native pause has closed the component before Rust.
                // No access to the original local record crosses Yield.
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
