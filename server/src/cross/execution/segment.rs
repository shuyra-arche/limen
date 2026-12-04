//! Unit-owned native segment material and its cooperative handoff.

use crate::cross::mapping::internal::Custody;
use crate::{
    basis::unit::{ExecutionMemory, Queue, UnitId},
    metal::processor::treaty::{self, extension::Supply},
};

use super::{
    Current, Entry, Error, KernelBinding, UnitPool, creation::immediate::publish_unit_with_space,
    with_unit_room,
};

/// Construct an ordinary Unit with one exclusive native
/// component supply. The supply is returned on failure or settled End.
///
/// # Safety
/// The entry satisfies `create`. The original native segment, material
/// and described hardware stay valid. A local profile requires the actual
/// installed Nest and a fixed-local supply. Recoverable or discardable
/// entry requires its exact native span and additional safety contract.
pub unsafe fn create_segment(
    units: &UnitPool,
    entry: Entry,
    supply: &'static Supply,
    nest: Option<&Custody<'_, '_>>,
) -> Result<UnitId, Error> {
    let processor = treaty::try_current_processor().ok_or(Error::Protection)?;
    if !treaty::cooperative_ready() || !treaty::can_switch() {
        return Err(Error::Unsupported);
    }
    let lease = supply.claim(processor).map_err(|error| match error {
        treaty::extension::ClaimError::Busy => Error::Busy,
        treaty::extension::ClaimError::Processor => Error::Unsupported,
    })?;
    publish_unit_with_space(
        units,
        KernelBinding {
            #[cfg(target_arch = "riscv64")]
            fault: None,
            entry,
            stoppable: false,
            affinity: supply.affinity(),
            queue: Queue::Ordinary,
            memory: ExecutionMemory::Direct,
            cage: None,
            span: None,
            extension: Some(lease),
        },
        None,
        nest.map(Custody::execution_binding),
    )
}

impl Current {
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
        let supply = with_unit_room(self.units, self.room, |units, room| {
            let (binding, _) = units.live(self.unit)?;
            match self.funded.map(|entry| entry.id) {
                None => room.check_unfunded(occupancy)?,
                Some(fund) if binding.queue == Queue::Funded(fund) => {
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
