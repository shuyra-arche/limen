//! Retain and execute the original Unit's native segment.
use crate::cross::occupancy::Error;
use crate::metal::processor::treaty;

impl super::Current {
    /// Execute the native segment supplied at this Unit's creation. The
    /// resident material remains owned by its exact Unit across Yield.
    ///
    /// # Safety
    /// The native body satisfies NativeSegment, including the admitted
    /// interrupt window, original controls and no unwinding or independent
    /// abandonment. A dispatcher may authorize terminal IRQ return only
    /// under `enter_discardable_segment`.
    pub unsafe fn run_segment(&mut self) -> Result<usize, Error> {
        if !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Unsupported);
        }
        let terminal = self.segment_terminal.ok_or(Error::Unsupported)?;
        let running = self.running()?;
        let occupancy = running.occupancy;
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        if self.funded.is_some()
            && (!treaty::stop_ready()
                || running.local.accounting().observed() != Ok(Some(occupancy)))
        {
            return Err(Error::Protection);
        }
        let supply = super::with_unit_room(self.units, self.room, |units, room| {
            let (binding, _) = units.live(self.id())?;
            match self.funded.map(|entry| entry.id) {
                None => room.check_unfunded(occupancy)?,
                Some(fund) if binding.class == crate::basis::room::Class::Funded(fund) => {
                    room.check_funded(fund, occupancy)?;
                }
                Some(_) => return Err(Error::State),
            }
            let supply = binding
                .extension
                .as_ref()
                .ok_or(Error::Unsupported)?
                .supply();
            if !supply.permits(processor) {
                return Err(Error::Unsupported);
            }
            Ok(supply)
        })?;
        // The lease remains in the original Live/Ending Unit record. Only
        // this actual occupancy may enter its resident native material.
        unsafe {
            supply.run(&mut || {
                // Every admitted group is closed before entering Rust.
                if self.funded.is_some() {
                    terminal.reject(format_args!("FAIL Limen funded segment pause\n"));
                }
                // An accepted IRQ may have retained and resumed this same
                // Window under a new occupancy before the native Pause.
                let Ok(original) = self.occupancy() else {
                    terminal.reject(format_args!("FAIL Limen native segment owner\n"));
                };
                if !treaty::try_current_processor().is_some_and(|id| supply.permits(id)) {
                    terminal.reject(format_args!("FAIL Limen native segment owner\n"));
                }
                if let Err(error) = self.yield_now() {
                    terminal.reject(format_args!("FAIL Limen native segment yield {error:?}\n"));
                }
                if !self.occupancy().is_ok_and(|next| next != original)
                    || !treaty::try_current_processor().is_some_and(|id| supply.permits(id))
                    || !treaty::cooperative_ready()
                    || !treaty::can_switch()
                {
                    terminal.reject(format_args!("FAIL Limen native segment resume\n"));
                }
            })
        }
        .ok_or(Error::Unsupported)
    }
}
