//! Kernel placement policy and the bindings retained through execution.

#[cfg(target_arch = "riscv64")]
use super::fault;
use super::{End, Error, Pool, State, UnitId, Units};
use crate::{
    basis::{
        cage::{CageBinding, CageRef},
        nest::{ContextId, ExecutionRef, NestId},
        room::FundId,
    },
    metal::processor::treaty::{Continuation, ProcessorId, extension::Lease},
};

/// The placement policy supplied for this Unit pool.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum KernelProfile {
    Direct,
    /// Retain the original Context and its actual source throughout execution.
    Context,
}

/// The dispatch class appointed when publishing the original Unit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Queue {
    Ordinary,
    Funded(FundId),
}

/// One admitted execution environment. Direct execution relies on the trusted
/// entry's resident code, stack and machine-profile contract. A Context keeps
/// its logical reference and the exact native association together; neither
/// half can be published or replaced independently during the Unit's lifetime.
pub(crate) enum ExecutionMemory<Native> {
    Direct,
    Context {
        reference: ExecutionRef,
        native: Native,
    },
}

impl<Native> ExecutionMemory<Native> {
    pub(crate) fn reference(&self) -> Option<&ExecutionRef> {
        match self {
            Self::Direct => None,
            Self::Context { reference, .. } => Some(reference),
        }
    }

    pub(crate) fn context(&self) -> Option<ContextId> {
        self.reference().map(ExecutionRef::context)
    }
}

impl<Native: Copy> ExecutionMemory<Native> {
    pub(crate) fn native(&self) -> Option<Native> {
        match self {
            Self::Direct => None,
            Self::Context { native, .. } => Some(*native),
        }
    }
}

/// Trusted entry and actual execution binding retained by one Unit.
pub struct KernelBinding<Entry, Native> {
    #[cfg(target_arch = "riscv64")]
    pub(crate) fault: Option<&'static fault::FaultSlot>,
    pub(crate) entry: Entry,
    pub(crate) stoppable: bool,
    pub(crate) affinity: Option<ProcessorId>,
    pub(crate) queue: Queue,
    pub(crate) memory: ExecutionMemory<Native>,
    pub(crate) cage: Option<CageBinding>,
    pub(crate) span: Option<(usize, usize)>,
    pub(crate) extension: Option<Lease>,
}

impl<Entry: 'static, Native: 'static> Pool<KernelBinding<Entry, Native>> {
    /// Observe the original Nest while the exact Unit retains its binding.
    pub fn nest(&self, unit: UnitId) -> Result<Option<NestId>, Error> {
        Ok(self.context(unit)?.map(ContextId::nest))
    }

    /// Logical access environment retained until the Unit's original Ended commit.
    pub fn context(&self, unit: UnitId) -> Result<Option<ContextId>, Error> {
        self.state.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.memory.context()))
        })?
    }

    /// Observe the original Cage while the exact Unit retains its binding.
    pub fn cage(&self, unit: UnitId) -> Result<Option<CageRef>, Error> {
        self.state.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.cage.as_ref().map(CageBinding::reference)))
        })?
    }
}

impl<Entry: 'static, Native: 'static> Units<KernelBinding<Entry, Native>> {
    /// A cancellation selected while this trusted cooperative entry still
    /// owns its stack. Only its contracted cutpoint can make the real leave.
    pub(crate) fn stopping_stack(
        &mut self,
        unit: UnitId,
    ) -> Result<Option<&'static Continuation>, Error> {
        match &self.record(unit)?.state {
            State::Ending {
                end: End::Cancelled,
                binding,
            } if binding.binding.stoppable => Ok(Some(binding.stack.context())),
            _ => Ok(None),
        }
    }
}
