//! Physical leaf effects paid for and accessed by the original native owner.
use super::{Error, ProjectionId};
use crate::{
    basis::cell::table::CellPage,
    metal::{identity::treaty::Slot, memory::mmu::internal::Translation},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct EffectTicket {
    pub(super) slot: Slot,
    pub(super) projection: ProjectionId,
}

pub(in crate::basis::nest) enum EffectSlot<T> {
    Vacant,
    Retained { projection: ProjectionId, native: T },
    Leased(ProjectionId),
}

pub(in crate::basis::nest) struct EffectStorage<T, const N: usize> {
    slots: [EffectSlot<T>; N],
}

impl<T, const N: usize> EffectStorage<T, N> {
    pub(in crate::basis::nest) const fn new() -> Self {
        Self {
            slots: [const { EffectSlot::Vacant }; N],
        }
    }

    pub(in crate::basis::nest) fn slots(&mut self) -> &mut [EffectSlot<T>] {
        &mut self.slots
    }
}

/// Prepaid leaf positions belonging to one installed or processor-local root.
pub struct CpuEffects<const N: usize>(EffectStorage<Translation<CellPage>, N>);

impl<const N: usize> CpuEffects<N> {
    pub const fn new() -> Self {
        Self(EffectStorage::new())
    }

    pub(in crate::basis::nest) fn slots(
        &'static mut self,
    ) -> &'static mut [EffectSlot<Translation<CellPage>>] {
        self.0.slots()
    }
}

impl<T> EffectStorage<T, 1> {
    pub(in crate::basis::nest) fn only(&self) -> &EffectSlot<T> {
        &self.slots[0]
    }

    pub(in crate::basis::nest) fn only_mut(&mut self) -> &mut EffectSlot<T> {
        &mut self.slots[0]
    }
}

impl<T> EffectSlot<T> {
    pub(in crate::basis::nest) fn original(&self) -> Option<ProjectionId> {
        match self {
            Self::Vacant => None,
            Self::Retained { projection, .. } | Self::Leased(projection) => Some(*projection),
        }
    }
    pub(super) fn vacant(slots: &[Self]) -> Result<Slot, Error> {
        slots
            .iter()
            .position(|slot| matches!(slot, Self::Vacant))
            .and_then(Slot::new)
            .ok_or(Error::Capacity)
    }

    pub(super) fn publish(&mut self, projection: ProjectionId, native: T) {
        assert!(matches!(self, Self::Vacant));
        *self = Self::Retained { projection, native };
    }

    pub(in crate::basis::nest) fn retained(&self, id: ProjectionId) -> Result<&T, Error> {
        match self {
            Self::Retained { projection, native } if *projection == id => Ok(native),
            _ => Err(Error::State),
        }
    }

    pub(super) fn lease(&mut self, id: ProjectionId) -> Result<T, Error> {
        self.retained(id)?;
        let Self::Retained { native, .. } = core::mem::replace(self, Self::Leased(id)) else {
            unreachable!("checked original retained effect")
        };
        Ok(native)
    }

    pub(super) fn finish(&mut self, id: ProjectionId, native: Option<T>) {
        assert!(matches!(self, Self::Leased(projection) if *projection == id));
        *self = match native {
            Some(native) => Self::Retained {
                projection: id,
                native,
            },
            None => Self::Vacant,
        };
    }
}
