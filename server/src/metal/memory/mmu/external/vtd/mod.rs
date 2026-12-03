//! Legacy VT-d root, requester binding and register invalidation ownership.

pub mod binding;
pub mod command;
mod description;
pub mod directory;
pub mod fault;
mod registers;
pub mod translation;
mod tree;

use crate::metal::{
    memory::access::treaty::register::RegisterWindow, platform::description::acpi::RemappingUnit,
};
use command::{CommandId, Operation};
pub use description::Description;
use directory::Storage;
use limen_treaty::model::PhysicalAddress;
use registers::{CONTEXT, IN_PROGRESS, Registers};
use translation::{Format, Visibility};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Window,
    Unsupported,
    Occupied,
    Root,
    Pending,
    Unconfirmed,
    Capacity,
    Exhausted,
    Stale,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum State {
    Idle,
    LoadingRoot,
    InvalidatingContext,
    InvalidatingTranslations,
    RefreshingContexts,
    RefreshingTranslations,
    Enabling,
    Enabled,
    Unconfirmed,
}

#[must_use]
pub struct Controller<'a> {
    registers: Registers<'a>,
    unit: RemappingUnit<'a>,
    storage: Storage<'a>,
    pending: Option<(CommandId, Operation)>,
    format: Format,
    state: State,
    root: Option<PhysicalAddress>,
    unconfirmed: Option<State>,
}

impl<'a> Controller<'a> {
    /// # Safety
    /// The mapping must be the described legacy VT-d unit, little endian,
    /// strongly ordered and uncached. The caller holds exclusive command
    /// authority, with no firmware command in flight or other writer until
    /// the last effect settles. The root and context mappings are the
    /// corresponding aligned, pinned page addresses, with writable WB CPU
    /// mappings. Retain both pages and their descendants through hardware
    /// use, even after loss of this owner. The sequence remains bound to
    /// this physical unit across reset; only a never-used unit may start it
    /// fresh. Old effects must already be settled before re-admission.
    pub unsafe fn admit(
        unit: RemappingUnit<'a>,
        window: &'a mut RegisterWindow<'_>,
        storage: Storage<'a>,
        visibility: Visibility,
    ) -> Result<Self, Error> {
        let registers = unsafe { Registers::admit(window, unit.registers()) }?;
        let format = registers
            .description()
            .format(unit.host_address_bits(), visibility);
        storage.validate(format)?;
        registers.validate_faults()?;
        let mut unit = Self {
            registers,
            unit,
            storage,
            pending: None,
            format,
            state: State::Idle,
            root: None,
            unconfirmed: None,
        };
        let iotlb = unit.registers.iotlb();
        if unit.registers.status() != 0
            || unit.registers.read(CONTEXT) & IN_PROGRESS != 0
            || unit.registers.read(iotlb) & IN_PROGRESS != 0
        {
            return Err(Error::Occupied);
        }
        Ok(unit)
    }

    pub fn description(&self) -> Description {
        self.registers.description()
    }

    /// Original firmware identity and device scopes of the admitted controller.
    pub fn unit(&self) -> RemappingUnit<'_> {
        self.unit
    }

    pub fn format39(&self) -> Option<Format> {
        self.description().supports_39().then_some(self.format)
    }

    pub fn state(&self) -> State {
        self.state
    }
    pub fn root(&self) -> Option<PhysicalAddress> {
        self.root
    }

    fn unconfirmed(&mut self) -> Error {
        self.unconfirmed = Some(self.state);
        self.state = State::Unconfirmed;
        Error::Unconfirmed
    }
}

#[cfg(test)]
#[path = "../../../../../../tests/metal/memory/mmu/x86_64/external/vtd/mod.rs"]
mod tests;
