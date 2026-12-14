//! Device Package supplying the original hardware through the open contract.

use limen_server::cross::custody::external::RequesterProvider;
use metal::model::PhysicalRange;
use {
    metal::memory::mmu::{
        external::usage::{Error as HandoffError, TreeBinding, controller::source::Route},
        treaty::{
            BindingChange, BindingControl, BindingObservation, BindingRejection, BindingSubmission,
        },
    },
    metal_aarch64::mmu::smmu::{
        self, Binding, Command, Context, Controller, Error, Refresh, translation::Format,
    },
};

pub(super) struct Provider<const LOSS: bool> {
    pub(super) controller: Controller<'static>,
    pub(super) lost_acknowledgement: bool,
    pub(super) withdrawals: usize,
    pub(super) lost_withdrawal: Option<BindingChange<Self>>,
}

// All physical commands are issued and observed by the original SMMUv3 unit.
unsafe impl<const LOSS: bool> BindingControl for Provider<LOSS> {
    type Context = Context;
    type Binding = Binding;
    type Refresh = Refresh;
    type Command = Command;
    type Error = Error;

    unsafe fn begin_binding(&mut self, context: impl Into<Context>) -> BindingSubmission<Self> {
        let change = unsafe { self.controller.begin_binding(context) }?;
        if LOSS && !self.lost_acknowledgement {
            self.lost_acknowledgement = true;
            return Err(BindingRejection::Unconfirmed {
                change,
                error: Error::Unconfirmed,
            });
        }
        Ok(change)
    }

    unsafe fn begin_refresh(
        &mut self,
        binding: Binding,
        refresh: Refresh,
    ) -> BindingSubmission<Self> {
        unsafe { BindingControl::begin_refresh(&mut self.controller, binding, refresh) }
    }

    unsafe fn begin_retirement(&mut self, binding: Binding) -> BindingSubmission<Self> {
        assert!(self.lost_withdrawal.is_none());
        self.withdrawals += 1;
        let change = unsafe { self.controller.begin_retirement(binding) }?;
        if LOSS && self.withdrawals == 1 {
            assert_eq!(self.controller.pending_change(binding), Some(change));
            self.lost_withdrawal = Some(change);
            return Err(BindingRejection::Unconfirmed {
                change,
                error: Error::Unconfirmed,
            });
        }
        Ok(change)
    }

    fn unsettled_change(&self) -> Option<BindingChange<Self>> {
        self.controller.unsettled_change()
    }

    fn observe_change(&mut self, change: BindingChange<Self>) -> BindingObservation<Self> {
        if let Some(original) = self.lost_withdrawal.take() {
            assert_eq!(change, original);
            assert_eq!(self.controller.unsettled_change(), Some(original));
        }
        self.controller.observe_change(change)
    }
}

// Use the original native format, root checks, and exact controller scope.
unsafe impl<const LOSS: bool> TreeBinding for Provider<LOSS> {
    type Format = Format;

    fn tree_context(
        &self,
        format: Format,
        root: u64,
        input: u32,
        tag: u32,
    ) -> Result<Context, Error> {
        self.controller.tree_context(format, root, input, tag)
    }

    fn busy() -> Error {
        Error::Busy
    }
    fn stale() -> Error {
        Error::Stale
    }
}

// The actual PCI function and controller range are both checked against the
// retained firmware path, independently of the logical qualification.
unsafe impl<const LOSS: bool> RequesterProvider for Provider<LOSS> {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, HandoffError> {
        let Route::DeviceTree(tree, host, rid) = route else {
            return Err(HandoffError::Scope);
        };
        let host = tree.node(host).ok_or(HandoffError::Scope)?;
        let route = host
            .pci_singleton_iommu_route(rid)
            .map_err(|_| HandoffError::Scope)?
            .ok_or(HandoffError::Scope)?;
        let registers = tree
            .node(route.controller)
            .and_then(|node| smmu::registers(node).ok().flatten());
        if registers != Some(self.controller.registers())
            || host.pci_ecam_function(rid).ok() != Some(function)
        {
            return Err(HandoffError::Scope);
        }
        Ok(route.input)
    }

    fn report(error: Error) -> u32 {
        error as u32
    }
}
