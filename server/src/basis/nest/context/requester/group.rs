//! A fixed pair of independently stopped RIDs in one translated source group.
//! Both bindings use the original Context root and tag. The second directory
//! use must return before its primary owner can withdraw and return the tree.
use super::super::{CellPage, DeviceRoot, device::Bound};
use super::*;
use crate::metal::memory::mmu::external::iommu::{self, Binding, Command, Effect};
use limen_treaty::model::{ByteLength, ExternalAddress};

/// Original PCI enable and DMA drain controls for the second physical member.
#[must_use]
pub struct RequesterPeer {
    pub function: EcamBusMaster<'static>,
    pub driver: &'static mut dyn RequesterDma,
}

/// State owned by the original source during its binding. The peer's binding
/// identifies its separately retained directory generation on this controller.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RequesterPairObservation {
    pub peer: Option<Binding>,
    pub pending: [bool; 2],
}

pub(super) struct Peer {
    control: RequesterPeer,
    pub(super) input: u32,
    native: Native,
    pending: bool,
}

enum Native {
    Idle,
    Publishing(Binding, Command),
    Active(Binding),
    Withdrawing(Binding, Command),
}

impl Peer {
    pub(super) fn check(
        &self,
        controller: &NativeController,
        primary: u32,
        root: &DeviceRoot,
        tag: u32,
    ) -> Result<(), Error> {
        match (controller, root) {
            (NativeController::Riscv(controller), DeviceRoot::Riscv(tree)) => controller
                .check_pair(primary, self.input, tree.physical(), tag)
                .map_err(Error::Iommu),
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }

    pub(super) fn advance_bound(
        &mut self,
        controller: &mut NativeController,
        usage: &Bound<CellPage>,
        closing: bool,
    ) -> Result<bool, iommu::Error> {
        match (controller, usage) {
            (NativeController::Riscv(controller), Bound::Riscv(usage)) => {
                self.advance(controller, usage.binding(), closing)
            }
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(iommu::Error::Stale),
        }
    }

    pub(super) fn ready(&self) -> bool {
        matches!(self.native, Native::Active(_))
    }

    pub(super) fn stopped(&mut self) -> Result<bool, Error> {
        self.control
            .function
            .enabled()
            .map(|v| !v)
            .map_err(|_| Error::State)
    }

    pub(super) fn supports(
        &self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: DmaDirection,
    ) -> bool {
        self.control.driver.supports(start, bytes, direction)
    }

    pub(super) unsafe fn submit(
        &mut self,
        start: ExternalAddress,
        bytes: ByteLength,
        direction: DmaDirection,
    ) -> Result<(), Error> {
        self.pending = true;
        unsafe { self.control.function.enable() }.map_err(|_| Error::State)?;
        if !unsafe { self.control.driver.submit(start, bytes, direction) } {
            return Err(Error::State);
        }
        Ok(())
    }

    pub(super) fn drain(&mut self) -> Result<bool, Error> {
        if self.pending {
            if !self.control.driver.drained() {
                return Ok(false);
            }
            self.control.function.stop().map_err(|_| Error::State)?;
            self.pending = false;
        }
        self.stopped()
    }

    pub(super) fn advance(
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
                let command = unsafe { controller.begin_bind(target) }?;
                let Some(Effect::Bound(binding)) = controller.unsettled_effect() else {
                    unreachable!("original peer publication")
                };
                self.native = Native::Publishing(binding, command);
            }
            Native::Publishing(binding, command) => {
                if controller.unsettled_effect() != Some(Effect::Bound(binding))
                    || controller.pending_command() != Some(command)
                {
                    return Err(iommu::Error::Stale);
                }
                controller.observe(command)?;
                self.native = Native::Active(binding);
            }
            Native::Active(_) if !closing => return Ok(true),
            Native::Active(binding) => {
                let command = unsafe { controller.begin_unbind(binding) }?;
                self.native = Native::Withdrawing(binding, command);
            }
            Native::Withdrawing(binding, command) => {
                if controller.unsettled_effect() != Some(Effect::Unbound(binding))
                    || controller.pending_command() != Some(command)
                {
                    return Err(iommu::Error::Stale);
                }
                controller.observe(command)?;
                self.native = Native::Idle;
            }
        }
        Ok(false)
    }
}

impl RequesterControl<NativeController> {
    fn rv_route(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        rid: u16,
        function: &EcamBusMaster<'_>,
    ) -> Result<u32, Error> {
        match &self.controller {
            NativeController::Riscv(controller) => native::dt_input(
                tree,
                host,
                rid,
                function.physical(),
                controller.registers(),
                |node| iommu::registers(node).ok().flatten(),
            ),
            #[cfg(not(target_arch = "riscv64"))]
            _ => Err(Error::Scope),
        }
    }
}

impl RequesterSlot {
    /// Form the complete group before exposing its stable source identity or
    /// issuing any physical audience. Membership is immutable thereafter.
    ///
    /// # Safety
    /// Own the complete fixed hardware group, its two exclusive original
    /// functions and both drain paths. Meet `admit` and `attach_dma` for
    /// both members, including all alias, routing and hotplug restrictions.
    pub unsafe fn with_peer(
        mut self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requesters: [u16; 2],
        mut peer: RequesterPeer,
    ) -> Result<Self, (Self, RequesterPeer, Error)> {
        let result = (|| {
            let local = self.0.get_mut().as_mut().ok_or(Error::Gone)?;
            if !local.qualified || local.peer.is_some() {
                return Err(Error::State);
            }
            if local
                .control
                .rv_route(tree, host, requesters[0], &local.control.function)
                != Ok(local.input)
            {
                return Err(Error::Scope);
            }
            let input = local
                .control
                .rv_route(tree, host, requesters[1], &peer.function)?;
            if input == local.input || peer.function.physical() == local.control.function.physical()
            {
                return Err(Error::Scope);
            }
            if peer.function.enabled().map_err(|_| Error::State)? {
                return Err(Error::Busy);
            }
            Ok(input)
        })();
        match result {
            Ok(input) => {
                self.0.get_mut().as_mut().expect("qualified source").peer = Some(Peer {
                    control: peer,
                    input,
                    native: Native::Idle,
                    pending: false,
                });
                Ok(self)
            }
            Err(error) => Err((self, peer, error)),
        }
    }

    /// Recheck both exact routes while the old complete group remains owned.
    pub fn recheck_pair(
        &self,
        tree: &DeviceTree<'_>,
        host: NodeId<'_>,
        requesters: [u16; 2],
    ) -> Result<(), Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = slot.as_mut().ok_or(Error::Gone)?;
        if !local.qualified {
            return Err(Error::Shut);
        }
        let Some(peer) = local.peer.as_ref() else {
            local.withdraw_qualification();
            return Err(Error::Scope);
        };
        if local
            .control
            .rv_route(tree, host, requesters[0], &local.control.function)
            == Ok(local.input)
            && local
                .control
                .rv_route(tree, host, requesters[1], &peer.control.function)
                == Ok(peer.input)
        {
            return Ok(());
        }
        local.withdraw_qualification();
        Err(Error::Scope)
    }

    /// Bounded source-owner discovery independent of the original issuer.
    pub fn observe_pair(
        &self,
        original: RequesterAssociation,
    ) -> Result<RequesterPairObservation, Error> {
        let slot = self.0.try_borrow().map_err(|_| Error::Busy)?;
        let local = slot.as_ref().ok_or(Error::Gone)?;
        let current = local
            .current
            .filter(|a| a.original == original)
            .ok_or(Error::Gone)?;
        let peer = local.peer.as_ref().ok_or(Error::Scope)?;
        let binding = match peer.native {
            Native::Idle => None,
            Native::Publishing(binding, _)
            | Native::Active(binding)
            | Native::Withdrawing(binding, _) => Some(binding),
        };
        Ok(RequesterPairObservation {
            peer: binding,
            pending: [current.dma_pending, peer.pending],
        })
    }

    /// Return both actual original stop controls only after all bindings,
    /// native commands, exclusions and continuous source uses have retired.
    pub fn reclaim_pair(&self) -> Result<(RequesterControl, RequesterPeer), Error> {
        let mut slot = self.0.try_borrow_mut().map_err(|_| Error::Busy)?;
        let local = slot.as_ref().ok_or(Error::Gone)?;
        let peer = local.peer.as_ref().ok_or(Error::Scope)?;
        if local.guarded_nest.is_some()
            || local.current.is_some()
            || local.dma.is_some()
            || local.reservation.is_some()
            || peer.pending
            || !matches!(peer.native, Native::Idle)
        {
            return Err(Error::Busy);
        }
        let local = slot.take().expect("checked group");
        let controller = match local.control.controller {
            NativeController::Riscv(c) => c,
            #[cfg(not(target_arch = "riscv64"))]
            _ => unreachable!("only a RISC-V route admits a peer"),
        };
        Ok((
            RequesterControl {
                controller,
                function: local.control.function,
            },
            local.peer.expect("original peer").control,
        ))
    }
}
