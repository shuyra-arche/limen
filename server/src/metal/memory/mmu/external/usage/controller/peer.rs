//! The second original PCI source, its native command and independent DMA drain.
use super::{Controller as NativeController, Error, RequesterBinding, Tree};
use crate::metal::{
    memory::{
        access::treaty::command::{CommandControl, Direction},
        mmu::{
            external::iommu::{self, Binding, Controller},
            treaty::{
                BindingChange, BindingControl, BindingEffect, BindingProgress, BindingRejection,
                BindingSubmission, TableMaterial,
            },
        },
    },
    platform::pci::EcamBusMaster,
};
use limen_treaty::model::{ByteLength, ExternalAddress};

/// Original PCI enable and DMA drain controls for the second physical member.
#[must_use]
pub struct RequesterPeer {
    pub function: EcamBusMaster<'static>,
    pub driver: &'static mut dyn CommandControl,
}

pub(crate) struct Peer {
    pub(crate) control: RequesterPeer,
    pub(crate) input: u32,
    native: Native,
    pub(crate) pending: bool,
}

enum Native {
    Idle,
    Pending(BindingChange<Controller<'static>>),
    Active(Binding),
}

impl Peer {
    pub(crate) fn new(control: RequesterPeer, input: u32) -> Self {
        Self {
            control,
            input,
            native: Native::Idle,
            pending: false,
        }
    }
    pub(crate) fn binding(&self) -> Option<Binding> {
        match self.native {
            Native::Idle => None,
            Native::Pending(change) => Some(change.effect().binding()),
            Native::Active(binding) => Some(binding),
        }
    }

    pub(crate) fn check<M: TableMaterial>(
        &self,
        controller: &NativeController,
        primary: u32,
        root: &Tree<M>,
        address: &crate::metal::memory::mmu::table::RootAddress,
        tag: u32,
    ) -> Result<(), Error> {
        if !address.matches(root.id()) {
            return Err(Error::Scope);
        }
        match (controller, root) {
            (NativeController::Riscv(controller), Tree::Riscv(_)) => controller
                .check_pair(primary, self.input, address.physical(), tag)
                .map_err(Error::Iommu),
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }

    pub(crate) fn advance_bound(
        &mut self,
        controller: &mut NativeController,
        primary: RequesterBinding,
        closing: bool,
    ) -> Result<bool, Error> {
        match (controller, primary) {
            (NativeController::Riscv(controller), RequesterBinding::Riscv(binding)) => {
                match self.advance(controller, binding, closing) {
                    Err(iommu::Error::Busy) => Ok(false),
                    other => other.map_err(Error::Iommu),
                }
            }
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Iommu(iommu::Error::Stale)),
        }
    }

    pub(crate) fn ready(&self) -> bool {
        matches!(self.native, Native::Active(_))
    }

    pub(crate) fn stopped(&mut self) -> Result<bool, Error> {
        self.control
            .function
            .enabled()
            .map(|v| !v)
            .map_err(|_| Error::State)
    }

    pub(crate) fn supports(
        &self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: Direction,
    ) -> bool {
        self.control
            .driver
            .supports(start.get(), bytes.get(), direction)
    }

    pub(crate) unsafe fn issue_claimed(
        &mut self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: Direction,
    ) -> Result<(), Error> {
        debug_assert!(self.pending);
        unsafe { self.control.function.enable() }.map_err(|_| Error::State)?;
        if !unsafe {
            self.control
                .driver
                .submit(start.get(), bytes.get(), direction)
        } {
            return Err(Error::State);
        }
        Ok(())
    }

    pub(crate) fn drain(&mut self) -> Result<bool, Error> {
        if self.pending {
            if !self.control.driver.drained() {
                return Ok(false);
            }
            self.control.function.stop().map_err(|_| Error::State)?;
            self.pending = false;
        }
        self.stopped()
    }

    fn advance(
        &mut self,
        controller: &mut Controller<'_>,
        primary: Binding,
        closing: bool,
    ) -> Result<bool, iommu::Error> {
        match self.native {
            Native::Idle if closing => return Ok(true),
            Native::Idle => {
                let mut target = primary.context();
                target.device = self.input;
                self.retain_submission(unsafe { controller.begin_binding(target) })?;
            }
            Native::Active(_) if !closing => return Ok(true),
            Native::Active(binding) => {
                self.retain_submission(unsafe { controller.begin_retirement(binding) })?;
            }
            Native::Pending(change) => match controller.observe_change(change) {
                BindingProgress::Pending => {}
                BindingProgress::Stale => return Err(iommu::Error::Stale),
                BindingProgress::Unconfirmed(error) => return Err(error),
                BindingProgress::Confirmed(BindingEffect::Bound(binding)) => {
                    self.native = Native::Active(binding);
                }
                BindingProgress::Confirmed(BindingEffect::Unbound(_)) => self.native = Native::Idle,
                BindingProgress::Confirmed(BindingEffect::Refreshed(_, _)) => {
                    unreachable!("peer binding cannot initiate a refresh")
                }
            },
        }
        Ok(false)
    }

    fn retain_submission(
        &mut self,
        submission: BindingSubmission<Controller<'_>>,
    ) -> Result<(), iommu::Error> {
        let (change, result) = match submission {
            Ok(change) => (change, Ok(())),
            Err(BindingRejection::Unconfirmed { change, error }) => (change, Err(error)),
            Err(BindingRejection::Rejected(error)) => return Err(error),
        };
        self.native = Native::Pending(change);
        result
    }
}
