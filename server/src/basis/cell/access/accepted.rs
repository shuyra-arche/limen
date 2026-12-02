//! Ordinary access preparation, acceptance and settlement.

use core::ptr;

use limen_treaty::model::{ByteLength, ByteRange, PhysicalAddress, PhysicalRange};

use super::super::{
    AccessConsumer, AccessId, AccessPreparation, AccessState, Admission, Audience, CellAccess,
    CellOrigin, CellSlot, Error, OrdinaryMaterial, Rights, Role, TurnAccess, TurnPlan,
};
use super::audience::{ConsumerKey, SourceSelection};

fn physical(base: PhysicalAddress, range: ByteRange) -> Result<PhysicalRange, Error> {
    let start = base
        .advance(ByteLength::new(range.start().get()))
        .ok_or(Error::Scope)?;
    start.range(range.length()).ok_or(Error::Scope)
}

/// Discovery snapshot of a real preparation. None of these copied values
/// authorizes acceptance after dropping protection.
pub(crate) struct PreparedAccess {
    receiver: &'static AccessPreparation,
    source: &'static CellOrigin,
    slot: &'static CellSlot,
    id: AccessId,
    range: ByteRange,
    rights: Rights,
    physical: PhysicalRange,
    pub(in crate::basis) audience: Option<Audience>,
}

impl AccessPreparation {
    pub(crate) fn discover(&'static self, id: AccessId) -> Result<PreparedAccess, Error> {
        let (slot, original_source, audience) = self.0.acquire(|state| {
            state
                .as_ref()
                .filter(|original| original.access.id == id)
                .map(|original| (original.slot, original.source, original.audience))
                .ok_or(Error::Scope)
        })??;
        slot.0.acquire(|state| {
            if state.generation != Some(id.0.scope().generation) {
                return Err(Error::Scope);
            }
            let ordinary = state.ordinary_mut()?;
            let base = ordinary.record()?.allocation.physical().start();
            let record = ordinary.accesses.original(id)?;
            if !matches!(record.state, AccessState::Prepared { receiver, source }
                if ptr::eq(receiver, self) && ptr::eq(source, original_source))
            {
                return Err(Error::Scope);
            }
            let physical = physical(base, record.range)?;
            Ok(PreparedAccess {
                receiver: self,
                audience,
                source: original_source,
                slot,
                id,
                range: record.range,
                rights: record.rights,
                physical,
            })
        })?
    }
}

impl PreparedAccess {
    /// Exclusively accept a retained ordinary Cell for the original direct consumer.
    /// The original access record releases the direct gate when it settles.
    pub(crate) fn accept_direct<T: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
        consumer: AccessConsumer,
        owner: &'static T,
    ) -> Result<AcceptedAccess, Error> {
        self.accept_for(
            held,
            consumer,
            Audience::Direct(ConsumerKey::of(owner)),
            true,
        )
    }

    pub(crate) fn check_fixed_ram(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let cell = held
            .access(&self.slot.0)
            .ok_or(Error::Scope)?
            .ordinary()?
            .record()?;
        let OrdinaryMaterial::Retained(ram) = &cell.storage else {
            return Err(Error::Access);
        };
        if ram
            .bytes_in(self.range)
            .is_some_and(|bytes| bytes.is_bare_range(self.physical))
        {
            Ok(())
        } else {
            Err(Error::Scope)
        }
    }
    pub(in crate::basis::cell) fn source(&self) -> &'static CellOrigin {
        self.source
    }
    pub(crate) fn region(&self) -> super::super::CellRegion {
        super::super::CellRegion {
            cell: self.id.0.scope(),
            bytes: self.range,
        }
    }

    pub(crate) fn physical(&self) -> PhysicalRange {
        self.physical
    }

    pub(crate) fn rights(&self) -> Rights {
        self.rights
    }

    pub(crate) fn slot(&self) -> &'static CellSlot {
        self.slot
    }

    pub(crate) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.source.0).expect("original Cell holding");
        self.slot.plan(plan);
        plan.insert(&self.receiver.0)
            .expect("original access receiver");
    }

    pub(in crate::basis) fn check_prepared(
        &self,
        held: &mut TurnAccess<'_>,
        target: Audience,
    ) -> Result<Audience, Error> {
        self.resolve_preparation(held, target, None)
    }

    fn resolve_preparation(
        &self,
        held: &mut TurnAccess<'_>,
        target: Audience,
        consumer: Option<(AccessConsumer, bool)>,
    ) -> Result<Audience, Error> {
        let cell_id = self.id.0.scope();
        let source = held.access(&self.source.0).expect("original Cell holding");
        let original = CellOrigin::original(source, cell_id)?;
        let permit = original.holding.resolve()?;
        if !ptr::eq(original.cell.slot(), self.slot)
            || permit.cell != cell_id
            || permit.role != Role::Ordinary
            || !permit.range.covers(self.range)
            || !permit.rights.covers(self.rights)
        {
            return Err(Error::Scope);
        }
        let (receiver, locked) = self.slot.together(held, &self.receiver.0);
        let original = receiver
            .as_ref()
            .filter(|p| p.access.id == self.id)
            .ok_or(Error::Scope)?;
        let audience = original
            .audience
            .filter(|allowed| allowed.covers(target))
            .ok_or(Error::Scope)?;
        if !ptr::eq(original.slot, self.slot) || !ptr::eq(original.source, self.source) {
            return Err(Error::Scope);
        }
        let state = locked.state;
        if state.generation != Some(cell_id.generation)
            || cell_id.slot != ptr::from_ref(self.slot).addr()
        {
            return Err(Error::Scope);
        }
        let slot = state.ordinary_mut()?;
        let cell = slot.record()?;
        if cell.admission != Admission::Open {
            return Err(Error::Shut);
        }
        if physical(cell.allocation.physical().start(), self.range)? != self.physical {
            return Err(Error::Scope);
        }
        if let Some((owner, exclusive)) = consumer {
            if exclusive && !matches!(cell.storage, OrdinaryMaterial::Retained(_)) {
                return Err(Error::Access);
            }
            slot.accesses.accept(
                &original.access,
                self.receiver,
                self.source,
                self.range,
                self.rights,
                owner,
                exclusive,
            )?;
        } else {
            slot.accesses.original(self.id)?.check_prepared_ordinary(
                &original.access,
                self.receiver,
                self.source,
                self.range,
                self.rights,
            )?;
        }
        Ok(audience)
    }

    /// Accept the exact discovered preparation under the complete plan.
    /// The caller must first check the target descriptor plan, exact
    /// original consumer and extent under this same protection.
    pub(in crate::basis) fn accept(
        &self,
        held: &mut TurnAccess<'_>,
        owner: AccessConsumer,
        target: Audience,
    ) -> Result<AcceptedAccess, Error> {
        self.accept_for(held, owner, target, false)
    }

    fn accept_for(
        &self,
        held: &mut TurnAccess<'_>,
        owner: AccessConsumer,
        target: Audience,
        exclusive: bool,
    ) -> Result<AcceptedAccess, Error> {
        let audience = self.resolve_preparation(held, target, Some((owner, exclusive)))?;
        let receiver = held.access(&self.receiver.0).expect("original receiver");
        let original = receiver.take().expect("validated prepared access");
        Ok(AcceptedAccess {
            slot: self.slot,
            access: original.access,
            audience,
            target,
        })
    }
}

/// Linear credential retained by the exact accepted consumer until settlement.
#[must_use]
pub(crate) struct AcceptedAccess {
    slot: &'static CellSlot,
    access: CellAccess,
    // Selected by the physical issuer and checked at the joint commit.
    audience: Audience,
    target: Audience,
}

impl AcceptedAccess {
    pub(in crate::basis) fn audiences(&self) -> [Audience; 2] {
        [self.audience, self.target]
    }

    pub(in crate::basis) fn matches_scope(
        &self,
        context: crate::basis::nest::ContextId,
        qualification: crate::basis::nest::QualificationId,
    ) -> bool {
        self.audience.matches_scope(context, qualification)
            && self.target.matches_scope(context, qualification)
    }

    pub(in crate::basis) fn admits_unit(
        &self,
        context: crate::basis::nest::ContextId,
        qualification: crate::basis::nest::QualificationId,
        unit: crate::basis::unit::UnitId,
    ) -> bool {
        self.audience.allows_unit(context, qualification, unit)
            && self.target.allows_unit(context, qualification, unit)
    }

    pub(in crate::basis) fn requester(
        &self,
        context: crate::basis::nest::identity::ContextId,
    ) -> Option<crate::basis::nest::identity::RequesterSlotId> {
        match self.target {
            Audience::Context(audience) if audience.context == context => match audience.sources {
                SourceSelection::Association(id) => Some(id.source),
                SourceSelection::Slot(source) => Some(source),
                _ => None,
            },
            _ => None,
        }
    }

    pub(in crate::basis) fn admits_requester(
        &self,
        context: crate::basis::nest::identity::ContextId,
        source: crate::basis::nest::identity::RequesterSlotId,
        reservation: Option<crate::basis::nest::identity::AssociationId>,
    ) -> bool {
        let member = match reservation {
            Some(id) if id.context == context && id.source == source => {
                Audience::reserved_source(id)
            }
            Some(_) => return false,
            None => Audience::selected_source(context, source),
        };
        self.audience.covers(member) && self.target.covers(member)
    }

    pub(crate) fn id(&self) -> AccessId {
        self.access.id
    }

    pub(crate) fn slot(&self) -> &'static CellSlot {
        self.slot
    }

    pub(in crate::basis) fn admission_open(
        &self,
        held: &super::super::CellTurn<'_>,
    ) -> Result<bool, Error> {
        if !ptr::eq(held.slot, self.slot)
            || held.state.generation != Some(self.id().0.scope().generation)
        {
            return Err(Error::Scope);
        }
        Ok(held.state.ordinary()?.record()?.admission == Admission::Open)
    }

    fn original_locked<'a>(
        &self,
        held: &'a mut super::super::CellTurn<'_>,
        owner: AccessConsumer,
        extent: PhysicalRange,
    ) -> Result<&'a mut super::super::AccessRecord, Error> {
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
        let record = slot.accesses.original(id)?;
        record.check_consumer(&self.access, owner)?;
        if physical(base, record.range)? != extent {
            return Err(Error::Scope);
        }
        Ok(record)
    }

    /// Validate the original accepted use and, for widening, match the
    /// new preparation to precisely the same Cell instance and byte range.
    /// The target holding is revalidated by accept.
    pub(in crate::basis) fn check_protection(
        &self,
        held: &mut super::super::CellTurn<'_>,
        owner: AccessConsumer,
        extent: PhysicalRange,
        old: Rights,
        replacement: Option<&PreparedAccess>,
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
    pub(in crate::basis) fn narrow(
        &self,
        held: &mut super::super::CellTurn<'_>,
        owner: AccessConsumer,
        extent: PhysicalRange,
    ) -> Result<(), Error> {
        let record = self.original_locked(held, owner, extent)?;
        if !matches!(record.rights, Rights::READ_WRITE | Rights::READ_EXECUTE) {
            return Err(Error::Access);
        }
        record.rights = Rights::READ;
        Ok(())
    }

    fn check_pair(
        &self,
        held: &mut super::super::CellTurn<'_>,
        owner: AccessConsumer,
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

    fn settle(&self, held: &mut super::super::CellTurn<'_>) {
        let id = self.access.id;
        let store = held
            .state
            .ordinary_mut()
            .expect("validated ordinary access store");
        store.accesses.settle(id);
    }

    /// Settle the old access after the consumer installs its replacement.
    pub(in crate::basis) fn settle_replaced(
        &self,
        held: &mut super::super::CellTurn<'_>,
        owner: AccessConsumer,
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
        held: &mut super::super::CellTurn<'_>,
        owner: AccessConsumer,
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
