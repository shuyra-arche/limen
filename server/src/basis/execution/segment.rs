//! Unit-owned native segment material and its cooperative handoff.

use crate::{
    basis::{nest::LocalNest, unit::UnitId},
    metal::processor::treaty::{self, extension::Supply},
};

use super::{Current, Entry, Error, Execution, KernelBinding, Queue};

impl Execution {
    /// Construct an ordinary Unit with one exclusive native
    /// component supply. The supply is returned on failure or settled End.
    ///
    /// # Safety
    /// The entry satisfies `create`. The original native segment, material
    /// and described hardware stay valid. A local profile requires the actual
    /// installed Nest and a fixed-local supply. Recoverable or discardable
    /// entry requires its exact native span and additional safety contract.
    pub unsafe fn create_segment(
        &self,
        entry: Entry,
        supply: &'static Supply,
        nest: Option<&LocalNest<'_, '_>>,
    ) -> Result<UnitId, Error> {
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        if !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Unsupported);
        }
        let lease = supply.claim(processor).map_err(|error| match error {
            treaty::extension::ClaimError::Busy => Error::Busy,
            treaty::extension::ClaimError::Processor => Error::Unsupported,
        })?;
        self.publish_unit_with_space(
            KernelBinding {
                entry,
                affinity: supply.affinity(),
                queue: Queue::Ordinary,
                nest: None,
                cage: None,
                span: None,
                extension: Some(lease),
            },
            None,
            nest.map(LocalNest::binding),
        )
    }
}

impl Current {
    /// Execute the native segment supplied at this Unit's creation. The
    /// resident material remains owned by its exact Unit across Yield.
    ///
    /// # Safety
    /// The native body satisfies NativeSegment, including the admitted
    /// interrupt window, original controls and no unwinding or independent
    /// abandonment. A dispatcher may authorize terminal IRQ return only
    /// under `Execution::enter_discardable_segment`.
    pub unsafe fn run_segment(&mut self) -> Result<usize, Error> {
        if !treaty::cooperative_ready() || !treaty::can_switch() {
            return Err(Error::Unsupported);
        }
        let occupancy = self.occupancy()?;
        let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
        if let Some(fund) = self.fund {
            fund.check_segment(&self.execution.room, &self.running()?.local, occupancy)?;
        }
        let supply = self.execution.with_unit_room(|units, room| {
            let (binding, _) = units.live(self.unit)?;
            match self.fund {
                None => room.check_unfunded(occupancy)?,
                Some(fund) if binding.queue == Queue::Funded(fund.id()) => {
                    room.check_occupied(occupancy)?;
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
        let terminal = self.execution.terminal;
        // The lease remains in the original Live/Ending Unit record. Only
        // this actual occupancy may enter its resident native material.
        unsafe {
            supply.run(&mut || {
                // Every admitted group is closed before entering Rust.
                if self.fund.is_some() {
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
