//! Native rootless DDTP authority for one closed, trusted PCI group.
use super::super::{
    DeviceOrder, Directory, Error,
    registers::{DirectoryWord, Registers},
};
use crate::metal::memory::access::treaty::register::RegisterWindow;
use limen_treaty::model::PhysicalRange;

pub(super) struct Selection<'a> {
    registers: Registers<'a>,
    original: DirectoryWord,
    pending: Option<DirectoryWord>,
    failed: bool,
}

impl<'a> Selection<'a> {
    /// # Safety
    /// Own the original controller, all source gates, DMA effects and fabric.
    /// An inherited translated or active queue configuration cannot be taken over.
    pub(super) unsafe fn admit(
        window: RegisterWindow<'a>,
        order: DeviceOrder,
    ) -> Result<Self, (RegisterWindow<'a>, Error)> {
        let (mut registers, original) = unsafe { Registers::from_owned(window, order) }?;
        if original.mode() != Directory::Off {
            return Err((registers.release(), Error::Mode));
        }
        let inactive = (|| {
            let (window, order) = registers.queue_window();
            order.fence();
            for status in [0x48, 0x4c, 0x50] {
                let value = unsafe { window.read_u32(status) }.map_err(|_| Error::Window)?;
                // CQ, FQ and PQ must be disabled, inactive and not busy.
                if u32::from_le(value) & (1 | 1 << 16 | 1 << 17) != 0 {
                    return Err(Error::Busy);
                }
            }
            Ok(())
        })();
        if let Err(error) = inactive {
            return Err((registers.release(), error));
        }
        Ok(Self {
            registers,
            original,
            pending: None,
            failed: false,
        })
    }

    pub(super) fn confirm_closed(&mut self) -> Result<(), Error> {
        if self.failed || self.pending.is_some() {
            return Err(Error::Unconfirmed);
        }
        if self.registers.observe_directory()?.0 != self.original.0 {
            self.failed = true;
            return Err(Error::Unconfirmed);
        }
        Ok(())
    }

    pub(super) fn release(self) -> RegisterWindow<'a> {
        self.registers.release()
    }

    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn scope(&self) -> PhysicalRange {
        self.registers.scope()
    }

    /// The caller excludes all traffic and has retained the affected group.
    pub(super) fn issue(&mut self, open: bool) -> Result<(), Error> {
        if self.failed {
            return Err(Error::Unconfirmed);
        }
        if self.pending.is_some() {
            return Err(Error::Busy);
        }
        let word = self.registers.observe_directory()?;
        let expected = self.original.0 | u64::from(!open);
        if word.0 != expected {
            self.failed = true;
            return Err(Error::Unconfirmed);
        }
        // Preserve the opaque directory PPN and WPRI fields. Neither fixed
        // mode walks a table. Final retirement reinstates the original Off word.
        let next = if open {
            DirectoryWord(self.original.off().0 | 1)
        } else {
            self.original.off()
        };
        self.pending = Some(next);
        self.registers.write_directory(next)
    }

    pub(super) fn observe(&mut self) -> Result<Directory, Error> {
        if self.failed {
            return Err(Error::Unconfirmed);
        }
        let next = self.pending.ok_or(Error::Mode)?;
        let actual = self.registers.observe_directory()?;
        if actual.0 != next.0 {
            self.failed = true;
            return Err(Error::Unconfirmed);
        }
        self.pending = None;
        Ok(actual.mode())
    }
}
