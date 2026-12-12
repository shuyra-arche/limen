use super::iommu;
use metal::memory::mmu::treaty::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingRejection, BindingSubmission,
};

impl From<iommu::Effect> for BindingEffect<iommu::Binding, iommu::Refresh> {
    fn from(effect: iommu::Effect) -> Self {
        match effect {
            iommu::Effect::Bound(binding) => Self::Bound(binding),
            iommu::Effect::Refreshed(binding, scope) => Self::Refreshed(binding, scope),
            iommu::Effect::Unbound(binding) => Self::Unbound(binding),
        }
    }
}

// The native queue retains its controller-scoped command and effect
// until the matching completion and ordering checks have settled.
unsafe impl BindingControl for iommu::Controller<'_> {
    type Context = iommu::Context<iommu::translation::Roots>;
    type Binding = iommu::Binding;
    type Refresh = iommu::Refresh;
    type Command = iommu::Command;
    type Error = iommu::Error;

    unsafe fn begin_binding(
        &mut self,
        context: impl Into<Self::Context>,
    ) -> BindingSubmission<Self> {
        let command =
            unsafe { self.begin_bind(context.into()) }.map_err(BindingRejection::Rejected)?;
        let effect = self.unsettled_effect().expect("accepted binding");
        Ok(BindingCommand::new(command, effect.into()))
    }

    unsafe fn begin_refresh(
        &mut self,
        binding: Self::Binding,
        scope: Self::Refresh,
    ) -> BindingSubmission<Self> {
        unsafe { iommu::Controller::begin_refresh(self, binding, scope) }
            .map(|command| BindingCommand::new(command, BindingEffect::Refreshed(binding, scope)))
            .map_err(BindingRejection::Rejected)
    }

    unsafe fn begin_retirement(&mut self, binding: Self::Binding) -> BindingSubmission<Self> {
        unsafe { self.begin_unbind(binding) }
            .map(|command| BindingCommand::new(command, BindingEffect::Unbound(binding)))
            .map_err(BindingRejection::Rejected)
    }

    fn unsettled_change(&self) -> Option<BindingChange<Self>> {
        Some(BindingCommand::new(
            self.pending_command()?,
            self.unsettled_effect()?.into(),
        ))
    }

    fn observe_change(&mut self, change: BindingChange<Self>) -> BindingObservation<Self> {
        change.observe(self.unsettled_change(), |command| {
            match self.observe(command) {
                Ok(effect) => Ok(Some(effect.into())),
                Err(iommu::Error::Busy) => Ok(None),
                Err(error) => Err(error),
            }
        })
    }
}

use metal::{
    memory::mmu::external::usage::{
        Error,
        controller::{
            peer,
            source::{RequesterProvider, Route, dt_input},
        },
    },
    model::{PhysicalAddress, PhysicalRange},
};
// Each member uses its separately checked original directory entry. Peer
// creation changes only the requester input of the admitted primary context.
unsafe impl RequesterProvider for iommu::Controller<'static> {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error> {
        match route {
            Route::DeviceTree(tree, host, rid) => {
                dt_input(tree, host, rid, function, self.registers(), |node| {
                    iommu::registers(node).ok().flatten()
                })
            }
            #[cfg(target_arch = "x86_64")]
            Route::Acpi(..) => Err(Error::Scope),
        }
    }
    fn report(error: Self::Error) -> u32 {
        error as u32
    }
    fn check_pair(
        &self,
        first: u32,
        second: u32,
        root: PhysicalAddress,
        tag: u32,
    ) -> Result<(), Error> {
        self.check_pair(first, second, root, tag)
            .map_err(|e| Error::Provider(Self::report(e)))
    }
    fn peer_context(binding: Self::Binding, input: u32) -> Result<Self::Context, Self::Error> {
        let mut context = binding.context();
        context.device = input;
        Ok(context)
    }
    fn describe(binding: Self::Binding) -> Option<peer::Binding> {
        let context = binding.context();
        let iommu::translation::Roots::Single(root) = context.root else {
            return None;
        };
        Some(peer::Binding {
            controller: binding.controller,
            generation: binding.generation,
            input: context.device,
            root,
            tag: context.pscid,
        })
    }
}
