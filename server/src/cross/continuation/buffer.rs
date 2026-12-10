//! Fixed initial User buffers qualified in the exact continuing Unit.
use super::{Current, Error};
use crate::{
    basis::nest::LinkId,
    metal::{
        memory::mmu::{internal::BootWords, treaty::Context},
        sync::treaty::{TurnMode, TurnWorkspace},
    },
};

/// Original output appointment, not a writable borrow. A resumed
/// occupancy must separately qualify the actual copy.
#[must_use]
pub struct BootOutput {
    unit: crate::basis::unit::UnitId,
    link: LinkId,
    position: &'static BootWords,
    address: u64,
}

impl Current {
    /// Copy the original two-word input under current Source authority.
    pub fn read_boot_words(&self, address: u64) -> Result<[u64; 2], Error> {
        let (source, native, _) = self.boot_word_source()?;
        if !source.accepts_input(native, address) {
            return Err(Error::Protection);
        }
        // This running Unit keeps the initial mapping live. There is no
        // suspension or exposed user reference across the native copy.
        unsafe { source.read(native) }.ok_or(Error::Protection)
    }

    /// Retain the identity of the original, fixed output position.
    pub fn prepare_boot_output(&self, address: u64) -> Result<BootOutput, Error> {
        let (position, native, link) = self.boot_word_source()?;
        if !position.accepts_output(native, address) {
            return Err(Error::Protection);
        }
        Ok(BootOutput {
            unit: self.id(),
            link,
            position,
            address,
        })
    }

    /// Requalify this Unit and exact original appointed output before copying.
    pub fn write_boot_words(&self, output: BootOutput, words: [u64; 5]) -> Result<(), Error> {
        self.write_boot_output(output, words)
    }

    pub(in crate::cross) fn write_boot_output<const N: usize>(
        &self,
        output: BootOutput,
        words: [u64; N],
    ) -> Result<(), Error> {
        let (source, native, link) = self.boot_word_source()?;
        if self.id() != output.unit
            || link != output.link
            || !core::ptr::eq(source, output.position)
            || !source.accepts_output(native, output.address)
        {
            return Err(Error::Protection);
        }
        unsafe { source.write(native, words) }
            .then_some(())
            .ok_or(Error::Protection)
    }

    fn boot_word_source(&self) -> Result<(&'static BootWords, Context, LinkId), Error> {
        let running = self.running()?;
        let occupancy = running.occupancy;
        let binding = self.units.state.acquire(|units| {
            let (unit, _) = units.live(occupancy.unit())?;
            unit.memory.native().ok_or(Error::Unsupported)
        })??;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.units.state).expect("Unit");
        plan.insert(&self.room.state).expect("Room");
        binding.plan(&mut plan).map_err(|_| Error::Protection)?;
        plan.acquire(TurnMode::Slow, |held| {
            let native = binding
                .check_execution(held)
                .map_err(|_| Error::Protection)?;
            if Some(native) != running.native {
                return Err(Error::Protection);
            }
            let position = binding
                .boot_words(held)
                .map_err(|_| Error::Protection)?
                .ok_or(Error::Unsupported)?;
            let (units, room) = held
                .access_pair(&self.units.state, &self.room.state)
                .expect("original owners");
            room.check_continuing(occupancy)?;
            if !running.local.on_stack(units.stack_range(occupancy.unit())?)
                || units
                    .live(occupancy.unit())?
                    .0
                    .memory
                    .native()
                    .map(|actual| actual.original.id)
                    != Some(binding.original.id)
            {
                return Err(Error::Protection);
            }
            Ok((position, native, binding.original.id))
        })?
    }
}
