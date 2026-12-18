//! Recheck or settle the original accepted use under the original Cell Turn.
use super::{AdoptedUse, UseCandidate, physical};
use crate::basis::cell::{Error, Rights, UseConsumer};
use core::ptr;
use metal::model::{ByteRange, PhysicalRange};

impl AdoptedUse {
    fn original<'a>(
        &self,
        held: &'a mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
    ) -> Result<(&'a super::super::UseRecord, PhysicalRange), Error> {
        let key = self.access.position(held)?;
        let slot = held.state.general_mut()?;
        let base = slot.record()?.plot.physical().start();
        let record = slot.uses.accepted(key, owner)?;
        Ok((record, physical(base, record.range)?))
    }

    fn original_locked<'a>(
        &self,
        held: &'a mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        extent: PhysicalRange,
    ) -> Result<&'a super::super::UseRecord, Error> {
        let (record, original) = self.original(held, owner)?;
        if original != extent {
            return Err(Error::Scope);
        }
        Ok(record)
    }

    /// A retained consumer may recover its original physical extent from
    /// the exact Cell, byte interval and unchanged access. Check these
    /// before allowing any native handoff to use the recovered evidence.
    pub(in crate::basis) fn original_extent(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        bytes: ByteRange,
        rights: Rights,
    ) -> Result<PhysicalRange, Error> {
        let (record, extent) = self.original(held, owner)?;
        if record.range != bytes {
            return Err(Error::Scope);
        }
        if record.rights != rights {
            return Err(Error::Access);
        }
        Ok(extent)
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
            && (!ptr::eq(self.slot(), input.slot)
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
        held.state
            .general_mut()?
            .uses
            .entries
            .get_mut(self.access.key)
            .ok_or(Error::Scope)?
            .narrow()
    }

    fn check_pair(
        &self,
        held: &mut crate::basis::cell::CellTurn<'_>,
        owner: UseConsumer,
        replacement: &Self,
        extent: PhysicalRange,
    ) -> Result<Rights, Error> {
        if !ptr::eq(self.slot(), replacement.slot())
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
        let key = self.access.position(held).expect("validated Cell");
        let store = held
            .state
            .general_mut()
            .expect("validated general access store");
        store.uses.settle(key);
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
