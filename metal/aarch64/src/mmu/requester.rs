use super::smmu;
use metal::memory::mmu::treaty::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingRejection, BindingSubmission,
};

impl From<smmu::Effect> for BindingEffect<smmu::Binding, smmu::Refresh> {
    fn from(effect: smmu::Effect) -> Self {
        match effect {
            smmu::Effect::Bound(binding) => Self::Bound(binding),
            smmu::Effect::Refreshed(binding, scope) => Self::Refreshed(binding, scope),
            smmu::Effect::Unbound(binding) => Self::Unbound(binding),
        }
    }
}

// The native queue retains its controller-scoped command and effect
// until the matching completion and ordering checks have settled.
unsafe impl BindingControl for smmu::Controller<'_> {
    type Context = smmu::Context;
    type Binding = smmu::Binding;
    type Refresh = smmu::Refresh;
    type Command = smmu::Command;
    type Error = smmu::Error;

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
        unsafe { smmu::Controller::begin_refresh(self, binding, scope) }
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
                Err(smmu::Error::Busy) => Ok(None),
                Err(error) => Err(error),
            }
        })
    }
}

use metal::{
    memory::mmu::external::usage::{
        Error,
        controller::source::{RequesterProvider, Route, dt_input},
    },
    model::PhysicalRange,
};
// Verify the stream input, physical controller and actual function together.
unsafe impl RequesterProvider for smmu::Controller<'static> {
    fn qualify(&self, route: Route<'_, '_>, function: PhysicalRange) -> Result<u32, Error> {
        match route {
            Route::DeviceTree(tree, host, rid) => {
                dt_input(tree, host, rid, function, self.registers(), |node| {
                    smmu::registers(node).ok().flatten()
                })
            }
            #[cfg(target_arch = "x86_64")]
            Route::Acpi(..) => Err(Error::Scope),
        }
    }
    fn report(error: Self::Error) -> u32 {
        error as u32
    }
}
