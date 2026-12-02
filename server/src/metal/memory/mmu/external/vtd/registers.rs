//! The exclusive legacy VT-d register window and its validated offsets.

use super::{Description, Error};
use crate::metal::memory::access::treaty::register::RegisterWindow;
use limen_treaty::model::PhysicalRange;

const VERSION: usize = 0;
pub(super) const CAPABILITY: usize = 0x08;
pub(super) const EXTENDED: usize = 0x10;
const COMMAND: usize = 0x18;
const STATUS: usize = 0x1c;
pub(super) const ROOT: usize = 0x20;
pub(super) const CONTEXT: usize = 0x28;
const FAULT_STATUS: usize = 0x34;
pub(super) const FAULT_VALID: u64 = 1 << 63;
pub(super) const FAULT_PENDING: u32 = 1 << 1;
pub(super) const FAULT_OVERFLOW: u32 = 1;

pub(super) const TRANSLATION: u32 = 1 << 31;
pub(super) const ROOT_POINTER: u32 = 1 << 30;
pub(super) const IN_PROGRESS: u64 = 1 << 63;
pub(super) const GLOBAL_CONTEXT: u64 = 1 << 61;
const GLOBAL_IOTLB: u64 = 1 << 60;

pub(super) struct Registers<'a> {
    window: RegisterWindow<'a>,
    description: Description,
}

impl<'a> Registers<'a> {
    /// # Safety
    /// The window maps this actual controller, exclusively owned by the caller.
    pub(super) unsafe fn admit(
        window: &'a mut RegisterWindow<'_>,
        physical: PhysicalRange,
    ) -> Result<Self, Error> {
        if physical != window.physical() || !window.supports_u64(CONTEXT) {
            return Err(Error::Window);
        }
        let version = unsafe { window.read_u32(VERSION) }.map_err(|_| Error::Window)?;
        let cap = unsafe { window.read_u64(CAPABILITY) }.map_err(|_| Error::Window)?;
        let extended = unsafe { window.read_u64(EXTENDED) }.map_err(|_| Error::Window)?;
        let description = Description::describe(version, cap, extended)?;
        let offset = description.iotlb_base();
        if offset < 0x40 || !window.supports_u64(offset + 8) {
            return Err(Error::Window);
        }
        Ok(Self {
            window: window.reborrow(),
            description,
        })
    }

    pub(super) fn validate_faults(&self) -> Result<(), Error> {
        let base = self.description.fault_base();
        let count = self.description.fault_count();
        if !self.window.supports_u32(FAULT_STATUS)
            || base < 0x40
            || !self.window.supports_u64(base + 16 * count - 8)
        {
            return Err(Error::Window);
        }
        Ok(())
    }

    pub(super) fn description(&self) -> Description {
        self.description
    }

    pub(super) fn iotlb(&self) -> usize {
        self.description.iotlb_base() + 8
    }

    pub(super) fn invalidate_translations(&mut self) {
        let command = IN_PROGRESS | GLOBAL_IOTLB | self.description.drain();
        self.write(self.iotlb(), command);
    }

    pub(super) fn fault_status(&mut self) -> u32 {
        unsafe { self.window.read_u32(FAULT_STATUS) }.expect("validated VT-d fault status")
    }

    pub(super) fn status(&mut self) -> u32 {
        unsafe { self.window.read_u32(STATUS) }.expect("validated VT-d status register")
    }
    pub(super) fn read(&mut self, offset: usize) -> u64 {
        unsafe { self.window.read_u64(offset) }.expect("validated VT-d register")
    }
    pub(super) fn write(&mut self, offset: usize, value: u64) {
        unsafe { self.window.write_u64(offset, value) }.expect("validated VT-d register");
    }
    pub(super) fn command(&mut self, command: u32) {
        unsafe { self.window.write_u32(COMMAND, command) }
            .expect("validated VT-d command register");
    }
}
