//! Kernel placement policy and the bindings retained through execution.

use super::super::{Error, Pool, UnitId};
use super::fault;
use crate::{
    basis::{
        cage::{CageBinding, CageLocator},
        nest::{ContextId, ExecutionRef, NestId},
        room::Class,
    },
    metal::processor::treaty::{ProcessorId, extension::Lease},
};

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
    pub(super) fault: Option<&'static fault::FaultSlot>,
    pub(crate) entry: Entry,
    pub(crate) stoppable: bool,
    pub(crate) affinity: Option<ProcessorId>,
    pub(crate) class: Class,
    pub(crate) memory: ExecutionMemory<Native>,
    pub(crate) cage: Option<CageBinding>,
    pub(crate) span: Option<(usize, usize)>,
    pub(crate) extension: Option<Lease>,
}

impl<Entry, Native> KernelBinding<Entry, Native> {
    /// An unpublished ordinary direct binding.
    pub(crate) fn new(entry_point: Entry, affinity: Option<ProcessorId>) -> Self {
        Self {
            fault: None,
            entry: entry_point,
            stoppable: false,
            affinity,
            class: Class::Ordinary,
            memory: ExecutionMemory::Direct,
            cage: None,
            span: None,
            extension: None,
        }
    }

    pub(crate) fn fault(&self) -> Option<&'static fault::FaultSlot> {
        self.fault
    }
}

impl<Entry: 'static, Native: 'static, Material: 'static, Supply>
    Pool<KernelBinding<Entry, Native>, Material, Supply>
{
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
    pub fn cage(&self, unit: UnitId) -> Result<Option<CageLocator>, Error> {
        self.state.acquire(|units| {
            Ok(units
                .binding(unit)?
                .and_then(|binding| binding.cage.as_ref().map(CageBinding::reference)))
        })?
    }
}
