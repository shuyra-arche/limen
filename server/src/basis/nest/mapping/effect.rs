//! Physical leaf effects paid for and accessed by the original native owner.
use super::{Error, ProjectionId};
use crate::{
    basis::cell::{Rights, table::CellPage},
    metal::{
        identity::treaty::Slot,
        memory::mmu::{external::usage::DeviceLeaf, internal::Translation},
    },
};
use limen_treaty::model::{ExternalRange, PhysicalRange};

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

pub(crate) struct EffectSlot<T>(Option<Entry<T>>);

pub(crate) struct EffectStorage<T, const N: usize> {
    slots: [EffectSlot<T>; N],
}

impl<T, const N: usize> EffectStorage<T, N> {
    pub(crate) const fn new() -> Self {
        Self {
            slots: [const { EffectSlot(None) }; N],
        }
    }

    pub(crate) fn slots(&mut self) -> &mut [EffectSlot<T>] {
        &mut self.slots
    }
}

/// Prepaid leaf positions belonging to one installed or processor-local root.
pub struct CpuEffects<const N: usize>(EffectStorage<Translation<CellPage>, N>);

impl<const N: usize> CpuEffects<N> {
    pub const fn new() -> Self {
        Self(EffectStorage::new())
    }

    pub(crate) fn slots(&'static mut self) -> &'static mut [EffectSlot<Translation<CellPage>>] {
        self.0.slots()
    }
}

impl<T> EffectStorage<T, 1> {
    pub(crate) fn only(&self) -> &EffectSlot<T> {
        &self.slots[0]
    }

    pub(crate) fn only_mut(&mut self) -> &mut EffectSlot<T> {
        &mut self.slots[0]
    }
}

impl<T> EffectSlot<T> {
    pub(crate) fn original(&self) -> Option<ProjectionId> {
        self.0.as_ref().map(|entry| entry.projection)
    }

    pub(super) fn vacant(slots: &[Self]) -> Result<Slot, Error> {
        slots
            .iter()
            .position(|slot| slot.0.is_none())
            .and_then(Slot::new)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn publish(&mut self, projection: ProjectionId, native: T) {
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

    pub(crate) fn retained(&self, id: ProjectionId) -> Result<&T, Error> {
        let entry = self
            .0
            .as_ref()
            .filter(|entry| entry.projection == id && !entry.leased)
            .ok_or(Error::State)?;
        Ok(&entry.native)
    }

    pub(crate) fn lease(&mut self, id: ProjectionId) -> Result<&mut T, Error> {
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

    pub(crate) fn finish(&mut self, id: ProjectionId, retained: bool) {
        self.editing(id).expect("preflighted effect lease");
        if retained {
            self.0.as_mut().expect("original effect").leased = false;
        } else {
            self.0 = None;
        }
    }
}

pub(crate) type DeviceEffects = EffectStorage<DeviceWork, 1>;

pub(crate) struct DeviceWork {
    pub(crate) qualification: &'static crate::basis::nest::Qualification,
    pub(crate) range: ExternalRange,
    pub(crate) physical: PhysicalRange,
    pub(crate) rights: Rights,
    pub(crate) leaf: Option<DeviceLeaf>,
}
