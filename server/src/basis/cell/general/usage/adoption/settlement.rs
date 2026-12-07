//! Recheck or settle the original accepted use under the original Cell Turn.
use super::{AdoptedUse, UseCandidate, physical};
use crate::basis::cell::{Error, Rights, UseConsumer};
use core::ptr;
use limen_treaty::model::PhysicalRange;

impl AdoptedUse {
    fn original_locked<'a>(
        &self,
        held: &'a mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        extent: PhysicalRange,
    ) -> Result<&'a crate::basis::cell::UseRecord<super::super::record::UseState>, Error> {
        if !ptr::eq(held.slot, self.slot) {
            return Err(Error::Scope);
        }
        let state = &mut *held.state;
        let id = self.access.id;
        if state.generation != Some(id.0.scope().generation) {
            return Err(Error::Scope);
        }
        let slot = state.ordinary_mut()?;
        let base = slot.record()?.allocation.physical().start();
        let record = slot.accesses.accepted(&self.access, owner)?;
        if physical(base, record.range)? != extent {
            return Err(Error::Scope);
        }
        Ok(record)
    }

    /// Validate the original accepted use and, for widening, match the
    /// new preparation to precisely the same Cell instance and byte range.
    /// The target holding is revalidated by accept.
    pub(crate) fn check_protection(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        extent: PhysicalRange,
        old: Rights,
        replacement: Option<&UseCandidate>,
    ) -> Result<(), Error> {
        let record = self.original_locked(held, owner, extent)?;
        if record.rights != old {
            return Err(Error::Access);
        }
        if let Some(input) = replacement
            && (!ptr::eq(self.slot, input.slot)
                || self.id().0.scope() != input.id.0.scope()
                || self.id() == input.id
                || record.range != input.range
                || input.physical != extent)
        {
            return Err(Error::Scope);
        }
        Ok(())
    }

    /// Narrow the original accepted access once the consumer has retired its previous write or execute effect.
    pub(crate) fn narrow(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        extent: PhysicalRange,
    ) -> Result<(), Error> {
        self.original_locked(held, owner, extent)?;
        held.state.ordinary_mut()?.accesses.narrow(self.id())
    }

    fn check_pair(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        replacement: &Self,
        extent: PhysicalRange,
    ) -> Result<Rights, Error> {
        if !ptr::eq(self.slot, replacement.slot)
            || self.id().0.scope() != replacement.id().0.scope()
            || self.id() == replacement.id()
        {
            return Err(Error::Scope);
        }
        let old = self.original_locked(held, owner, extent)?;
        if old.rights != Rights::READ {
            return Err(Error::Access);
        }
        let range = old.range;
        let new = replacement.original_locked(held, owner, extent)?;
        if !matches!(new.rights, Rights::READ_WRITE | Rights::READ_EXECUTE) || new.range != range {
            return Err(Error::Access);
        }
        Ok(new.rights)
    }

    fn settle(&self, held: &mut crate::basis::cell::CellTurn<'_>) {
        let id = self.access.id;
        let store = held
            .state
            .ordinary_mut()
            .expect("validated ordinary access store");
        store.accesses.settle(id);
    }

    /// Settle the old access after the consumer installs its replacement.
    pub(crate) fn settle_replaced(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        replacement: &Self,
        extent: PhysicalRange,
    ) -> Result<(), Error> {
        self.check_pair(held, owner, replacement, extent)?;
        self.settle(held);
        Ok(())
    }

    /// Validate every original access before settling any of them.
    pub(crate) fn finish_locked(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        extent: PhysicalRange,
        rights: Rights,
        replacement: Option<&Self>,
    ) -> Result<(), Error> {
        if let Some(replacement) = replacement {
            if !self
                .check_pair(held, owner, replacement, extent)?
                .covers(rights)
            {
                return Err(Error::Scope);
            }
            replacement.settle(held);
        } else {
            let record = self.original_locked(held, owner, extent)?;
            if !record.rights.covers(rights) {
                return Err(Error::Scope);
            }
        }
        self.settle(held);
        Ok(())
    }
}
