//! The second original PCI source, its native command and independent DMA drain.
use super::{Controller as NativeController, Error, RequesterBinding};
use crate::model::{ByteLength, ExternalAddress};
use crate::{
    memory::{
        access::treaty::command::{CommandControl, Direction},
        mmu::{
            external::iommu::{self, Binding, Controller},
            table::{RootAddress, TableId},
            treaty::{
                BindingChange, BindingControl, BindingEffect, BindingProgress, BindingRejection,
                BindingSubmission,
            },
        },
    },
    pci::EcamBusMaster,
};

/// Original PCI enable and DMA drain controls for the second physical member.
#[must_use]
pub struct RequesterPeer {
    pub function: EcamBusMaster<'static>,
    pub driver: &'static mut dyn CommandControl,
}

pub struct Peer {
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
    pub fn function(&self) -> &EcamBusMaster<'static> {
        &self.control.function
    }
    pub fn input(&self) -> u32 {
        self.input
    }
    pub fn pending(&self) -> bool {
        self.pending
    }

    /// Reserve the drain obligation before either member can issue.
    pub fn claim(&mut self) {
        assert!(!self.pending);
        self.pending = true;
    }

    /// # Safety
    /// This member has neither enabled its function nor issued its command.
    pub unsafe fn cancel_unissued(&mut self) {
        assert!(self.pending);
        self.pending = false;
    }

    pub fn into_control(self) -> RequesterPeer {
        assert!(!self.pending && matches!(self.native, Native::Idle));
        self.control
    }

    pub fn new(control: RequesterPeer, input: u32) -> Self {
        Self {
            control,
            input,
            native: Native::Idle,
            pending: false,
        }
    }
    pub fn binding(&self) -> Option<Binding> {
        match self.native {
            Native::Idle => None,
            Native::Pending(change) => Some(change.effect().binding()),
            Native::Active(binding) => Some(binding),
        }
    }

    pub(super) fn check(
        &self,
        controller: &Controller<'_>,
        primary: u32,
        root: TableId,
        address: &RootAddress,
        tag: u32,
    ) -> Result<(), Error> {
        if !address.matches(root) {
            return Err(Error::Scope);
        }
        controller
            .check_pair(primary, self.input, address.physical(), tag)
            .map_err(Error::Iommu)
    }

    pub fn advance_bound(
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
            _ => Err(Error::Iommu(iommu::Error::Stale)),
        }
    }

    pub fn ready(&self) -> bool {
        matches!(self.native, Native::Active(_))
    }

    pub fn stopped(&mut self) -> Result<bool, Error> {
        self.control
            .function
            .enabled()
            .map(|v| !v)
            .map_err(|_| Error::State)
    }

    pub fn supports(
        &self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: Direction,
    ) -> bool {
        self.control
            .driver
            .supports(start.get(), bytes.get(), direction)
    }

    pub unsafe fn issue_claimed(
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

    pub fn drain(&mut self) -> Result<bool, Error> {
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
