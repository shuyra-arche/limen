//! Identical binding contract implementation for the two queued backends.
//! Hardware command, directory and completion ownership remains native.

use super::{iommu, smmu};
use crate::metal::memory::mmu::treaty::{
    BindingChange, BindingCommand, BindingControl, BindingEffect, BindingObservation,
    BindingRejection, BindingSubmission,
};

macro_rules! queued_binding {
    ($backend:ident, $context:ty) => {
        impl From<$backend::Effect> for BindingEffect<$backend::Binding, $backend::Refresh> {
            fn from(effect: $backend::Effect) -> Self {
                match effect {
                    $backend::Effect::Bound(binding) => Self::Bound(binding),
                    $backend::Effect::Refreshed(binding, scope) => Self::Refreshed(binding, scope),
                    $backend::Effect::Unbound(binding) => Self::Unbound(binding),
                }
            }
        }

        // The native queue retains its controller-scoped command and effect
        // until the matching completion and ordering checks have settled.
        unsafe impl BindingControl for $backend::Controller<'_> {
            type Context = $context;
            type Binding = $backend::Binding;
            type Refresh = $backend::Refresh;
            type Command = $backend::Command;
            type Error = $backend::Error;

            unsafe fn begin_binding(
                &mut self,
                context: impl Into<Self::Context>,
            ) -> BindingSubmission<Self> {
                let command = unsafe { self.begin_bind(context.into()) }
                    .map_err(BindingRejection::Rejected)?;
                let effect = self.unsettled_effect().expect("accepted binding");
                Ok(BindingCommand::new(command, effect.into()))
            }

            unsafe fn begin_refresh(
                &mut self,
                binding: Self::Binding,
                scope: Self::Refresh,
            ) -> BindingSubmission<Self> {
                unsafe { $backend::Controller::begin_refresh(self, binding, scope) }
                    .map(|command| {
                        BindingCommand::new(command, BindingEffect::Refreshed(binding, scope))
                    })
                    .map_err(BindingRejection::Rejected)
            }

            unsafe fn begin_retirement(
                &mut self,
                binding: Self::Binding,
            ) -> BindingSubmission<Self> {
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
                        Err($backend::Error::Busy) => Ok(None),
                        Err(error) => Err(error),
                    }
                })
            }
        }
    };
}

queued_binding!(iommu, iommu::Context<iommu::translation::Roots>);
queued_binding!(smmu, smmu::Context);
