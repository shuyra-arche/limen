//! Portable builds have no native admission and cannot own a local MMU control.
use super::{InternalFormat, native_installation::NativeInstallation};
use crate::memory::mmu::treaty::SwitchError;
use crate::model::{InternalAddress, PhysicalAddress};
use core::convert::Infallible;

pub(super) struct Unavailable(Infallible);

// An uninhabited control cannot issue a write, fence or completion receipt.
unsafe impl NativeInstallation for Unavailable {
    type Controls = ();
    type Profile = ();

    fn check(_: usize) -> Result<(), SwitchError> {
        Err(SwitchError::Context)
    }

    unsafe fn observe() -> Result<(), SwitchError> {
        Err(SwitchError::Context)
    }

    fn profile(&self) {
        match self.0 {}
    }
    fn physical_root(&self, _: ()) -> Option<PhysicalAddress> {
        match self.0 {}
    }
    fn supports(&self, _: (), _: ()) -> bool {
        match self.0 {}
    }
    fn prepare_table(&self, _: (), _: InternalFormat, _: PhysicalAddress) -> Option<()> {
        match self.0 {}
    }
    unsafe fn install(&self, _: ()) {
        match self.0 {}
    }
    unsafe fn order_table(&self) {
        match self.0 {}
    }
    unsafe fn synchronize_tree(&self) {
        match self.0 {}
    }
    unsafe fn synchronize_leaf(&self, _: InternalAddress) {
        match self.0 {}
    }
    unsafe fn synchronize_instructions(&self) {
        match self.0 {}
    }
}

impl crate::memory::mmu::internal::user_buffer::UserBuffer for Unavailable {}
