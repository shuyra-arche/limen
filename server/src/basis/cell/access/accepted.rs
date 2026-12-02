//! Ordinary access preparation, acceptance and settlement.

use core::ptr;

use limen_treaty::model::{ByteLength, ByteRange, PhysicalAddress, PhysicalRange};

use super::super::{
    AccessConsumer, AccessId, AccessPreparation, AccessState, Admission, Audience, CellAccess,
    CellOrigin, CellSlot, Error, Rights, Role, TurnAccess, TurnPlan,
};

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
            let cell = ordinary.record.as_ref().ok_or(Error::Scope)?;
            let record = ordinary.accesses.original(id)?;
            if !matches!(record.state, AccessState::Prepared { receiver, source }
                if ptr::eq(receiver, self) && ptr::eq(source, original_source))
            {
                return Err(Error::Scope);
            }
            let physical = physical(cell.allocation.physical().start(), record.range)?;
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

#[derive(Clone, Copy)]
enum Acceptance {
    Shared(AccessConsumer),
    Exclusive(AccessConsumer),
}

impl PreparedAccess {
    /// Accept the original command consumer's exclusive physical access.
    pub(crate) fn accept_direct_dma(
        &self,
        held: &mut TurnAccess<'_>,
        consumer: AccessConsumer,
        owner: usize,
    ) -> Result<AcceptedAccess, Error> {
        self.accept_exclusive(held, consumer, Audience::DirectDma(owner))
    }

    pub(in crate::basis) fn check_fixed_ram(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let cell = held
            .access(&self.slot.0)
            .ok_or(Error::Scope)?
            .ordinary()?
            .record
            .as_ref()
            .ok_or(Error::Scope)?;
        let super::super::OrdinaryMaterial::Retained(ram) = &cell.storage else {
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
    pub(in crate::basis) fn region(&self) -> super::super::CellRegion {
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
        acceptance: Option<Acceptance>,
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
        let ordinary = state.ordinary_mut()?;
        let cell = ordinary.record.as_ref().ok_or(Error::Scope)?;
        if cell.admission != Admission::Open {
            return Err(Error::Shut);
        }
        if physical(cell.allocation.physical().start(), self.range)? != self.physical {
            return Err(Error::Scope);
        }
        if matches!(acceptance, Some(Acceptance::Exclusive(_)))
            && !matches!(cell.storage, super::super::OrdinaryMaterial::Retained(_))
        {
            return Err(Error::Access);
        }
        let store = &mut ordinary.accesses;
        match acceptance {
            Some(Acceptance::Shared(owner)) => store.accept_shared(
                &original.access,
                self.receiver,
                self.source,
                self.range,
                self.rights,
                owner,
            )?,
            Some(Acceptance::Exclusive(owner)) => store.accept_exclusive(
                &original.access,
                self.receiver,
                self.source,
                self.range,
                self.rights,
                owner,
            )?,
            None => store.original(self.id)?.check_prepared_ordinary(
                &original.access,
                self.receiver,
                self.source,
                self.range,
                self.rights,
            )?,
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
        self.accept_with(held, target, Acceptance::Shared(owner))
    }

    /// Accept the sole retained access and establish its exclusive gate.
    pub(in crate::basis) fn accept_exclusive(
        &self,
        held: &mut TurnAccess<'_>,
        owner: AccessConsumer,
        target: Audience,
    ) -> Result<AcceptedAccess, Error> {
        self.accept_with(held, target, Acceptance::Exclusive(owner))
    }

    fn accept_with(
        &self,
        held: &mut TurnAccess<'_>,
        target: Audience,
        acceptance: Acceptance,
    ) -> Result<AcceptedAccess, Error> {
        let audience = self.resolve_preparation(held, target, Some(acceptance))?;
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
    pub(in crate::basis) fn admits_unit(
        &self,
        context: crate::basis::nest::identity::ContextId,
        unit: crate::basis::unit::UnitId,
    ) -> bool {
        match self.target {
            Audience::Cpu(original) => original == context,
            Audience::Units(original, members) => original == context && members.contains(&unit),
            _ => false,
        }
    }

    pub(in crate::basis) fn requester(
        &self,
        context: crate::basis::nest::identity::ContextId,
    ) -> Option<crate::basis::nest::identity::RequesterSlotId> {
        match self.target {
            Audience::Reserved(id) if id.context == context => Some(id.source),
            Audience::Requester(original, source) if original == context => Some(source),
            _ => None,
        }
    }

    pub(in crate::basis) fn admits_requester(
        &self,
        context: crate::basis::nest::identity::ContextId,
        source: crate::basis::nest::identity::RequesterSlotId,
        reservation: Option<crate::basis::nest::identity::RequesterReservation>,
    ) -> bool {
        let member = match reservation {
            Some(id) if id.context == context && id.source == source => Audience::Reserved(id),
            Some(_) => return false,
            None => Audience::Requester(context, source),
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
        let record = held.state.ordinary()?.record.as_ref().ok_or(Error::Scope)?;
        Ok(record.admission == Admission::Open)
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
        let ordinary = state.ordinary_mut()?;
        let cell = ordinary.record.as_ref().ok_or(Error::Scope)?;
        let base = cell.allocation.physical().start();
        let record = ordinary.accesses.original(id)?;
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

    fn settle(&self, held: &mut super::super::CellTurn<'_>, owner: AccessConsumer) {
        let store = &mut held
            .state
            .ordinary_mut()
            .expect("validated ordinary access store")
            .accesses;
        store
            .settle(&self.access, owner)
            .expect("validated original accepted access");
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
        self.settle(held, owner);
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
            replacement.settle(held, owner);
        } else {
            let record = self.original_locked(held, owner, extent)?;
            if !record.rights.covers(rights) {
                return Err(Error::Scope);
            }
        }
        self.settle(held, owner);
        Ok(())
    }
}
