//! Bus-master command access for one exclusively held PCI endpoint.
use crate::metal::memory::access::treaty::register::RegisterWindow;
use limen_treaty::model::PhysicalRange;

pub mod memory_decode;

const COMMAND: usize = 4;
const BUS_MASTER: u8 = 1 << 2;

#[derive(Debug, Eq, PartialEq)]
pub enum Error {
    Window,
    Function,
    Unconfirmed,
    Unavailable,
}

/// Holds the configuration window independently of the endpoint's DMA maps.
pub struct EcamBusMaster<'a> {
    configuration: RegisterWindow<'a>,
    order: fn(),
    identity: u32,
}

impl<'a> EcamBusMaster<'a> {
    /// # Safety
    /// The window must be the complete ECAM page of the intended live function.
    /// Retain exclusive command/configuration access, its routing and device
    /// identity (including across reset or removal) for this ownership period.
    /// The platform must permit byte command accesses and supply PCI ordering.
    pub unsafe fn admit(
        mut configuration: RegisterWindow<'a>,
        order: fn(),
    ) -> Result<Self, (RegisterWindow<'a>, Error)> {
        let page = configuration.physical();
        if page.length().get() != 4096
            || !page.start().get().is_multiple_of(4096)
            || !configuration.supports_u32(0)
        {
            return Err((configuration, Error::Window));
        }
        let identity = u32::from_le(unsafe { configuration.read_u32(0) }.expect("ECAM page"));
        let vendor = identity as u16;
        let header = unsafe { configuration.read_u8(0x0e) }.expect("ECAM page") & 0x7f;
        if matches!(vendor, 0 | u16::MAX) || header != 0 {
            return Err((configuration, Error::Function));
        }
        Ok(Self {
            configuration,
            order,
            identity,
        })
    }

    pub fn physical(&self) -> PhysicalRange {
        self.configuration.physical()
    }

    /// Observe only this function's current command bit.
    pub fn enabled(&mut self) -> Result<bool, Error> {
        Ok(self.command()? & BUS_MASTER != 0)
    }

    /// Confirm the source gate. Previously issued work still belongs to the
    /// original device, interconnect and translation owners.
    pub fn stop(&mut self) -> Result<(), Error> {
        self.set(false)
    }

    /// # Safety
    /// The caller authorizes the exact source to issue requests and has
    /// installed and retained every required translation, buffer and control.
    pub unsafe fn enable(&mut self) -> Result<(), Error> {
        self.set(true)
    }

    pub fn into_configuration(self) -> RegisterWindow<'a> {
        self.configuration
    }

    fn command(&mut self) -> Result<u8, Error> {
        (self.order)();
        let command = unsafe { self.configuration.read_u8(COMMAND) }.expect("ECAM command");
        let identity = u32::from_le(unsafe { self.configuration.read_u32(0) }.expect("ECAM page"));
        if identity != self.identity {
            return Err(Error::Unconfirmed);
        }
        Ok(command)
    }

    fn set(&mut self, enabled: bool) -> Result<(), Error> {
        let old = self.command()?;
        let value = if enabled {
            old | BUS_MASTER
        } else {
            old & !BUS_MASTER
        };
        if old != value {
            unsafe { self.configuration.write_u8(COMMAND, value) }.expect("ECAM command");
        }
        if self.enabled()? != enabled {
            return Err(Error::Unconfirmed);
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../../tests/metal/platform/pci.rs"]
mod tests;
