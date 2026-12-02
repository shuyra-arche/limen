//! Retain the PCI function and its current BAR0 for ordered, synchronous reads.
use super::{BUS_MASTER, COMMAND, EcamBusMaster, Error};
use crate::metal::{
    memory::access::treaty::register::RegisterWindow,
    platform::description::treaty::devicetree::Node,
};
use core::cell::{Cell, RefCell};
use limen_treaty::model::ExternalAddress;

const MEMORY: u8 = 2;
const BAR0: usize = 0x10;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Gate {
    Open,
    Closing,
    Disabled,
}

/// A single processor owns both the function configuration and its data window.
/// This profile has one prepaid read position and no autonomous device work.
pub struct MemoryDecode<'a> {
    source: RefCell<EcamBusMaster<'a>>,
    registers: RefCell<RegisterWindow<'a>>,
    original: u32,
    gate: Cell<Gate>,
    occupied: Cell<bool>,
}

impl<'a> MemoryDecode<'a> {
    /// # Safety
    /// The trusted controller owns this endpoint's complete idle, 32-bit,
    /// non-prefetchable memory BAR0. The register window has its actual size
    /// and device attributes. Exclude peer accesses, hotplug, bridge edits,
    /// external configuration and outstanding transactions until withdrawal.
    pub unsafe fn admit(
        mut source: EcamBusMaster<'a>,
        registers: RegisterWindow<'a>,
        host: Node<'_, '_>,
        requester: u16,
    ) -> Result<Self, (EcamBusMaster<'a>, RegisterWindow<'a>, Error)> {
        let mut check = || -> Result<u32, Error> {
            if host
                .pci_ecam_function(requester)
                .map_err(|_| Error::Window)?
                != source.physical()
                || source.command()? & (BUS_MASTER | MEMORY) != MEMORY
            {
                return Err(Error::Function);
            }
            let original =
                u32::from_le(unsafe { source.configuration.read_u32(BAR0) }.expect("ECAM BAR0"));
            let size = registers.physical().length();
            if original == 0
                || original & 15 != 0
                || !size.get().is_power_of_two()
                || !u64::from(original).is_multiple_of(size.get())
            {
                return Err(Error::Window);
            }
            let bus = ExternalAddress::new(u64::from(original))
                .range(size)
                .ok_or(Error::Window)?;
            let window = host.pci_memory_window().map_err(|_| Error::Window)?;
            if window.resolve(bus).map_err(|_| Error::Window)? != registers.physical() {
                return Err(Error::Window);
            }
            Ok(original)
        };
        let original = match check() {
            Ok(original) => original,
            Err(error) => return Err((source, registers, error)),
        };
        Ok(Self {
            source: RefCell::new(source),
            registers: RefCell::new(registers),
            original,
            gate: Cell::new(Gate::Open),
            occupied: Cell::new(false),
        })
    }

    fn command(&self) -> Result<u8, Error> {
        let mut source = self.source.borrow_mut();
        let command = source.command()?;
        let bar = u32::from_le(unsafe { source.configuration.read_u32(BAR0) }.expect("ECAM BAR0"));
        if bar != self.original || command & BUS_MASTER != 0 {
            return Err(Error::Unconfirmed);
        }
        Ok(command)
    }

    /// Reserve exactly one synchronous 32-bit register read on the original BAR.
    pub fn claim(&self, offset: usize) -> Result<BarRead<'_, 'a>, Error> {
        if self.gate.get() != Gate::Open || self.occupied.get() {
            return Err(Error::Unavailable);
        }
        if !offset.is_multiple_of(4) || !self.registers.borrow().supports_u32(offset) {
            return Err(Error::Window);
        }
        if self.command()? & MEMORY == 0 {
            return Err(Error::Unconfirmed);
        }
        self.occupied.set(true);
        Ok(BarRead {
            owner: self,
            offset,
        })
    }

    /// Close arrival immediately. Keep the mapping and decode live while the
    /// original read is still claimed. A failed readback retains both windows.
    pub fn withdraw(&self) -> Result<bool, Error> {
        if self.gate.get() == Gate::Disabled {
            return Ok(true);
        }
        self.gate.set(Gate::Closing);
        if self.occupied.get() {
            return Ok(false);
        }
        let command = self.command()?;
        if command & MEMORY != 0 {
            let mut source = self.source.borrow_mut();
            unsafe { source.configuration.write_u8(COMMAND, command & !MEMORY) }
                .expect("ECAM command");
            (source.order)();
        }
        if self.command()? & MEMORY != 0 {
            return Err(Error::Unconfirmed);
        }
        self.gate.set(Gate::Disabled);
        Ok(true)
    }

    pub fn into_windows(self) -> Result<(EcamBusMaster<'a>, RegisterWindow<'a>), Self> {
        if self.gate.get() != Gate::Disabled {
            return Err(self);
        }
        Ok((self.source.into_inner(), self.registers.into_inner()))
    }
}

/// Dropping an unissued synchronous read cancels that reservation. No
/// autonomous operation, borrowed register pointer or response escapes it.
#[must_use]
pub struct BarRead<'owner, 'a> {
    owner: &'owner MemoryDecode<'a>,
    offset: usize,
}

impl BarRead<'_, '_> {
    /// # Safety
    /// The reserved register permits a nondestructive 32-bit PCI read with no
    /// downstream effects. The caller is authorized to observe the register.
    pub unsafe fn read(self) -> Result<u32, Error> {
        if self.owner.command()? & MEMORY == 0 {
            return Err(Error::Unconfirmed);
        }
        let order = self.owner.source.borrow().order;
        order();
        let word = unsafe { self.owner.registers.borrow_mut().read_u32(self.offset) }
            .map_err(|_| Error::Window)?;
        order();
        Ok(u32::from_le(word))
    }
}

impl Drop for BarRead<'_, '_> {
    fn drop(&mut self) {
        self.owner.occupied.set(false);
    }
}
