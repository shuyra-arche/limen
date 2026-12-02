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

struct Entry<T> {
    projection: ProjectionId,
    native: T,
    leased: bool,
}

pub(in crate::basis::nest) struct EffectSlot<T>(Option<Entry<T>>);

pub(in crate::basis::nest) struct EffectStorage<T, const N: usize> {
    slots: [EffectSlot<T>; N],
}

impl<T, const N: usize> EffectStorage<T, N> {
    pub(in crate::basis::nest) const fn new() -> Self {
        Self {
            slots: [const { EffectSlot(None) }; N],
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
        self.0.as_ref().map(|entry| entry.projection)
    }

    pub(super) fn vacant(slots: &[Self]) -> Result<Slot, Error> {
        slots
            .iter()
            .position(|slot| slot.0.is_none())
            .and_then(Slot::new)
            .ok_or(Error::Capacity)
    }

    pub(super) fn publish(&mut self, projection: ProjectionId, native: T) {
        assert!(
            self.0
                .replace(Entry {
                    projection,
                    native,
                    leased: false
                })
                .is_none()
        );
    }

    pub(in crate::basis::nest) fn retained(&self, id: ProjectionId) -> Result<&T, Error> {
        let entry = self
            .0
            .as_ref()
            .filter(|entry| entry.projection == id && !entry.leased)
            .ok_or(Error::State)?;
        Ok(&entry.native)
    }

    pub(super) fn lease(&mut self, id: ProjectionId) -> Result<&mut T, Error> {
        let entry = self
            .0
            .as_mut()
            .filter(|entry| entry.projection == id && !entry.leased)
            .ok_or(Error::State)?;
        entry.leased = true;
        Ok(&mut entry.native)
    }

    pub(super) fn editing(&self, id: ProjectionId) -> Result<&T, Error> {
        let entry = self
            .0
            .as_ref()
            .filter(|entry| entry.projection == id && entry.leased)
            .ok_or(Error::State)?;
        Ok(&entry.native)
    }

    pub(super) fn editing_mut(&mut self, id: ProjectionId) -> Result<&mut T, Error> {
        let entry = self
            .0
            .as_mut()
            .filter(|entry| entry.projection == id && entry.leased)
            .ok_or(Error::State)?;
        Ok(&mut entry.native)
    }

    pub(super) fn finish(&mut self, id: ProjectionId, retained: bool) {
        self.editing(id).expect("preflighted effect lease");
        if retained {
            self.0.as_mut().expect("original effect").leased = false;
        } else {
            self.0 = None;
        }
    }
}
