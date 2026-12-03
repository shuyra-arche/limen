//! Exclusive access to the admitted AMD-Vi register window.

use super::{Description, Error};
use crate::metal::memory::access::treaty::register::RegisterWindow;

pub(super) const TABLE: usize = 0;
pub(super) const COMMANDS: usize = 8;
pub(super) const CONTROL: usize = 0x18;
const EXCLUSION: usize = 0x20;
pub(super) const FEATURES: usize = 0x30;
pub(super) const HEAD: usize = 0x2000;
pub(super) const TAIL: usize = 0x2008;
pub(super) const STATUS: usize = 0x2020;
pub(super) const ENABLE: u64 = 1 | (1 << 12);
pub(super) const RUNNING: u64 = 1 << 4;

pub(super) struct Registers<'a> {
    window: RegisterWindow<'a>,
    description: Description,
}

impl<'a> Registers<'a> {
    /// # Safety
    /// The original window is the verified, exclusively owned controller.
    pub(super) unsafe fn admit(window: &'a mut RegisterWindow<'_>) -> Result<Self, Error> {
        let features = unsafe { window.read_u64(FEATURES) }.expect("checked AMD-Vi register");
        let description = Description::describe(features);
        if !description.invalidate_all() {
            return Err(Error::Unsupported);
        }
        let mut registers = Self {
            window: window.reborrow(),
            description,
        };
        if registers.read(CONTROL) != 0
            || registers.read(EXCLUSION) & 1 != 0
            || registers.read(STATUS) != 0
        {
            return Err(Error::Occupied);
        }
        Ok(registers)
    }

    pub(super) fn description(&self) -> Description {
        self.description
    }

    pub(super) fn read(&mut self, register: usize) -> u64 {
        unsafe { self.window.read_u64(register) }.expect("checked AMD-Vi register")
    }
    pub(super) fn write(&mut self, register: usize, value: u64) {
        unsafe { self.window.write_u64(register, value) }.expect("checked AMD-Vi register");
    }
}
