//! Kernel placement policy and the bindings retained through execution.

use super::{Error, Pool, UnitId, continuation::fault};
use {
    crate::basis::{
        cage::{self, CageLocator},
        nest::{DeckId, NestId, Seat},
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
    Context { reference: Seat, native: Native },
}

impl<Native> ExecutionMemory<Native> {
    pub(crate) fn reference(&self) -> Option<&Seat> {
        match self {
            Self::Direct => None,
            Self::Context { reference, .. } => Some(reference),
        }
    }

    pub(crate) fn context(&self) -> Option<DeckId> {
        self.reference().map(Seat::context)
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

/// Which processors may nominate this Unit. This permits nomination, not
/// native entry or use of a Deck on another processor.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Affinity {
    Any,
    Fixed(ProcessorId),
    Paired {
        original: ProcessorId,
        peer: ProcessorId,
    },
}

impl Affinity {
    pub(crate) fn original(self) -> Option<ProcessorId> {
        match self {
            Self::Any => None,
            Self::Fixed(processor) => Some(processor),
            Self::Paired { original, .. } => Some(original),
        }
    }

    pub(crate) fn fixed(self, processor: ProcessorId) -> bool {
        self == Self::Fixed(processor)
    }

    pub(crate) fn paired(self) -> bool {
        match self {
            Self::Paired { .. } => true,
            _ => false,
        }
    }
}

/// Trusted entry and actual execution binding retained by one Unit.
pub struct KernelBinding<Entry, Native> {
    pub(super) first: Option<&'static super::FirstAdmission>,
    pub(super) fault: Option<&'static fault::FaultSlot>,
    pub(crate) entry: Entry,
    pub(crate) stoppable: bool,
    pub(crate) affinity: Affinity,
    pub(crate) class: Class,
    pub(crate) memory: ExecutionMemory<Native>,
    pub(crate) cage: Option<cage::Binding>,
    pub(crate) span: Option<(usize, usize)>,
    pub(crate) extension: Option<Lease>,
}

/// Only these obligations survive return of the native stack. Keep the
/// extension claimed until Cross has released the original Seat and Cage.
#[must_use]
pub(crate) struct Release {
    pub(crate) seat: Option<Seat>,
    pub(crate) cage: Option<cage::Binding>,
    pub(crate) extension: Option<Lease>,
}

impl<Entry, Native> KernelBinding<Entry, Native> {
    pub(super) fn into_release(self) -> Release {
        Release {
            seat: match self.memory {
                ExecutionMemory::Direct => None,
                ExecutionMemory::Context { reference, .. } => Some(reference),
            },
            cage: self.cage,
            extension: self.extension,
        }
    }

    /// An unpublished ordinary direct binding.
    pub(crate) fn new(entry_point: Entry, affinity: Option<ProcessorId>) -> Self {
        Self {
            first: None,
            fault: None,
            entry: entry_point,
            stoppable: false,
            affinity: affinity.map_or(Affinity::Any, Affinity::Fixed),
            class: Class::Ordinary,
            memory: ExecutionMemory::Direct,
            cage: None,
            span: None,
            extension: None,
        }
    }

    pub(crate) fn defer_first(&mut self, first: &'static super::FirstAdmission) {
        assert!(self.first.is_none() && first.decision().is_none());
        self.first = Some(first);
    }

    pub(crate) fn awaits(&self, first: &super::FirstAdmission) -> bool {
        self.first
            .is_some_and(|original| core::ptr::eq(original, first))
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
        Ok(self.context(unit)?.map(DeckId::nest))
    }

    /// Logical access environment retained until the Unit's original Ended commit.
    pub fn context(&self, unit: UnitId) -> Result<Option<DeckId>, Error> {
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
                .and_then(|binding| binding.cage.as_ref().map(cage::Binding::reference)))
        })?
    }
}
