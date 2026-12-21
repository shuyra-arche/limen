//! Kernel placement policy and the bindings retained through execution.

use super::{Error, Pool, UnitId, continuation::fault};
use {
    crate::basis::{
        cage::{self, CageLocator},
        mapping::{DeckId, NestId, Seat},
        room::FundId,
    },
    metal::processor::treaty::{ProcessorId, extension::Lease},
};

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
    // The optional Fund is fixed at creation. Room owns admission and accounting.
    pub(crate) fund: Option<FundId>,
    // None uses the trusted entry's resident direct environment. Only
    // the original Seat carries the Deck. The native source position
    // belongs to that seat from publication through the Ended commit.
    memory: Option<(Seat, Native)>,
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
            seat: self.memory.map(|(seat, _)| seat),
            cage: self.cage,
            extension: self.extension,
        }
    }

    pub(crate) fn deck(&self) -> Option<DeckId> {
        self.memory.as_ref().map(|(seat, _)| seat.deck())
    }

    pub(crate) fn retained_seat(&self) -> Option<(DeckId, &Native)> {
        self.memory
            .as_ref()
            .map(|(seat, position)| (seat.deck(), position))
    }

    pub(crate) fn retain_seat(&mut self, seat: Seat, position: Native) {
        assert!(self.memory.is_none());
        self.memory = Some((seat, position));
    }

    /// An unpublished ordinary direct binding.
    pub(crate) fn new(entry_point: Entry, affinity: Option<ProcessorId>) -> Self {
        Self {
            first: None,
            fault: None,
            entry: entry_point,
            stoppable: false,
            affinity: affinity.map_or(Affinity::Any, Affinity::Fixed),
            fund: None,
            memory: None,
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
        Ok(self.deck(unit)?.map(DeckId::nest))
    }

    /// Logical access environment retained until the Unit's original Ended commit.
    pub fn deck(&self, unit: UnitId) -> Result<Option<DeckId>, Error> {
        self.state
            .acquire(|units| Ok(units.binding(unit)?.and_then(KernelBinding::deck)))?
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
