//! General access preparation, acceptance and settlement.

use core::ptr;

use metal::model::{ByteRange, PhysicalRange};

use super::{Audience, Consumer, Id, Mark, Palm, Spec, audience::ConsumerKey};
use crate::basis::material::{
    CellLocator, CellPermit, CellStorage, CellTurn, Error, GeneralMaterial, Grip, Key, Rights,
    TurnAccess, TurnPlan,
};
use crate::basis::pend::{HoldingAccess, PreparedUse, RegisteredUse, Registration};

use crate::basis::cell::physical;

/// Discovery snapshot of a real preparation. None of these copied values
/// authorizes acceptance after dropping protection.
pub(crate) struct Hint {
    receiver: &'static Palm,
    source: HoldingAccess<CellPermit>,
    slot: &'static CellStorage,
    id: Id,
    range: ByteRange,
    rights: Rights,
    physical: PhysicalRange,
    pub(crate) audience: Audience,
}

impl Palm {
    pub(crate) fn discover_access(&'static self, id: Id) -> Result<Hint, Error> {
        let (slot, key, audience) = self.0.acquire(|state| {
            Self::lookup(state, id).map(|(grip, audience)| (grip.slot, grip.key, *audience))
        })??;
        slot.0.acquire(|state| {
            if state.generation != Some(id.0.scope().generation) {
                return Err(Error::Scope);
            }
            let general = state.general()?;
            let extent = general.record()?.plot.physical();
            let (source, range, rights) = general.grips.preparation(key, self)?;
            let physical = physical(extent, range).ok_or(Error::Scope)?;
            Ok(Hint {
                receiver: self,
                audience,
                source,
                slot,
                id,
                range,
                rights,
                physical,
            })
        })?
    }
}

impl Hint {
    pub(crate) fn id(&self) -> Id {
        self.id
    }

    /// Exclusively accept a retained general Cell for the original direct consumer.
    /// The original access record releases the direct gate when it settles.
    pub(crate) fn accept_direct<T: 'static>(
        &self,
        held: &mut TurnAccess<'_>,
        consumer: Consumer,
        owner: &'static T,
        control: &PreparedUse,
    ) -> Result<Access, Error> {
        self.accept_for(
            held,
            consumer,
            Audience::Direct(ConsumerKey::of(owner)),
            true,
            &[Some(control)],
        )
    }

    pub(crate) fn check_fixed_ram(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let cell = held
            .access(&self.slot.0)
            .ok_or(Error::Scope)?
            .general()?
            .record()?;
        let GeneralMaterial::Retained(ram) = &cell.storage else {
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
    pub(crate) fn slice(&self) -> crate::basis::cell::Slice {
        crate::basis::cell::Slice {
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

    pub(crate) fn slot(&self) -> &'static CellStorage {
        self.slot
    }

    pub(crate) fn plan_access<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) -> Result<(), Error> {
        self.slot.plan(plan);
        plan.insert(&self.receiver.0)
            .expect("original access receiver");
        Ok(self.source.plan(plan)?)
    }

    pub(crate) fn check_prepared(
        &self,
        held: &mut TurnAccess<'_>,
        target: Audience,
    ) -> Result<Audience, Error> {
        self.resolve_preparation(held, target, None)
            .map(|_| self.audience)
    }

    fn resolve_preparation(
        &self,
        held: &mut TurnAccess<'_>,
        target: Audience,
        consumer: Option<(Consumer, bool)>,
    ) -> Result<Audience<2>, Error> {
        let cell_id = self.id.0.scope();
        self.source.check_access(
            held,
            cell_id,
            self.slot,
            self.range,
            Spec {
                rights: self.rights,
                audience: Some(self.audience),
            },
        )?;
        let (receiver, locked) = self.slot.together(held, &self.receiver.0);
        let (original, selected) = Palm::lookup(receiver, self.id)?;
        let audience = selected.pair(target).ok_or(Error::Scope)?;
        if *selected != self.audience {
            return Err(Error::Scope);
        }
        let key = original.position(&locked)?;
        let slot = locked.state.general_mut()?;
        let cell = slot.record()?;
        if !cell.admission.is_open() {
            return Err(Error::Shut);
        }
        if physical(cell.plot.physical(), self.range).ok_or(Error::Scope)? != self.physical {
            return Err(Error::Scope);
        }
        if let Some((owner, exclusive)) = consumer {
            if exclusive && !matches!(cell.storage, GeneralMaterial::Retained(_)) {
                return Err(Error::Access);
            }
            slot.grips.accept(
                key,
                self.receiver,
                self.source,
                self.range,
                self.rights,
                owner,
                exclusive,
            )?;
        } else {
            slot.grips
                .check_prepared(key, self.receiver, self.source, self.range, self.rights)?;
        }
        Ok(audience)
    }

    /// Accept the exact discovered preparation under the complete plan.
    /// The caller must first check the target descriptor plan, exact
    /// original consumer and extent under this same protection.
    pub(crate) fn accept(
        &self,
        held: &mut TurnAccess<'_>,
        owner: Consumer,
        target: Audience,
    ) -> Result<Access, Error> {
        self.accept_for(held, owner, target, false, &[])
    }

    /// Accept a physical use with other exact uses still prepared in this
    /// Turn. Their independent branches may consume the same edge supply.
    pub(crate) fn accept_after(
        &self,
        held: &mut TurnAccess<'_>,
        owner: Consumer,
        target: Audience,
        earlier: &[Option<&PreparedUse>],
    ) -> Result<Access, Error> {
        self.accept_for(held, owner, target, false, earlier)
    }

    fn accept_for(
        &self,
        held: &mut TurnAccess<'_>,
        owner: Consumer,
        target: Audience,
        exclusive: bool,
        earlier: &[Option<&PreparedUse>],
    ) -> Result<Access, Error> {
        let physical = self.source.prepare_use(held, owner)?;
        // The physical edge commits before these outer roles. They must
        // name distinct branches so their per-index ordinals cannot alias.
        if earlier
            .iter()
            .flatten()
            .any(|other| other.pend_id() == physical.pend_id())
        {
            return Err(Error::Scope);
        }
        PreparedUse::check_group(
            held,
            earlier
                .iter()
                .copied()
                .flatten()
                .chain(core::iter::once(&physical)),
        )?;
        let audience = self.resolve_preparation(held, target, Some((owner, exclusive)))?;
        let receiver = held.access(&self.receiver.0).expect("original receiver");
        let (grip, _) = receiver.take().expect("validated prepared access");
        Ok(Access {
            grip,
            audience,
            physical: physical.publish(held),
        })
    }
}

/// A consumer owns the original Grip together with the actual Pend edge
/// and the intersection of its two audience selections until settlement.
#[must_use]
pub(crate) struct Access {
    // Both selections stay immutable in the same admitted scope.
    grip: Grip,
    audience: Audience<2>,
    physical: RegisteredUse,
}

impl Access {
    pub(in crate::basis::material) fn direct(
        cell: CellLocator,
        key: Key<()>,
        audience: Audience,
        physical: RegisteredUse,
    ) -> Self {
        Self {
            grip: Grip {
                slot: cell.slot(),
                generation: cell.id().generation,
                key,
            },
            audience: audience.pair(audience).expect("exact direct consumer"),
            physical,
        }
    }

    /// The original physical use belongs to this accepted access revision.
    /// A consumer must settle it only after the actual effect has ended.
    pub(crate) fn registration(&self) -> Registration {
        self.physical.locator()
    }

    pub(crate) fn audiences(&self) -> [Audience; 2] {
        self.audience.members()
    }

    pub(crate) fn matches_scope(
        &self,
        deck: crate::basis::mapping::DeckId,
        qualification: crate::basis::mapping::QualificationId,
    ) -> bool {
        self.audience.matches_scope(deck, qualification)
    }

    pub(crate) fn admits_unit(
        &self,
        deck: crate::basis::mapping::DeckId,
        qualification: crate::basis::mapping::QualificationId,
        unit: crate::basis::unit::UnitId,
    ) -> bool {
        self.audiences()
            .into_iter()
            .all(|audience| audience.allows_unit(deck, qualification, unit))
    }

    pub(crate) fn pier(
        &self,
        deck: crate::basis::mapping::identity::DeckId,
    ) -> Option<crate::basis::mapping::identity::PierId> {
        self.audiences()[1].pier(deck)
    }

    pub(crate) fn admits_pier(
        &self,
        deck: crate::basis::mapping::identity::DeckId,
        source: crate::basis::mapping::identity::PierId,
        reservation: Option<crate::basis::mapping::identity::LinkId>,
    ) -> bool {
        let member = match reservation {
            Some(id) if id.deck == deck && id.source == source => Audience::reserved_source(id),
            Some(_) => return false,
            None => Audience::selected_source(deck, source),
        };
        self.audiences()
            .into_iter()
            .all(|audience| audience.covers(member))
    }

    pub(crate) fn id(&self) -> Id {
        self.grip.id()
    }

    pub(crate) fn slot(&self) -> &'static CellStorage {
        self.grip.slot
    }

    pub(crate) fn admission_open(&self, held: &CellTurn<'_>) -> Result<bool, Error> {
        self.grip.position(held)?;
        Ok(held.state.general()?.record()?.admission.is_open())
    }
}

impl Access {
    fn original<'a>(
        &self,
        held: &'a mut CellTurn<'_>,
        owner: Consumer,
    ) -> Result<(&'a Mark, PhysicalRange), Error> {
        let key = self.grip.position(held)?;
        let slot = held.state.general_mut()?;
        let extent = slot.record()?.plot.physical();
        let record = slot.grips.accepted(key, owner)?;
        Ok((record, physical(extent, record.range).ok_or(Error::Scope)?))
    }

    fn original_locked<'a>(
        &self,
        held: &'a mut CellTurn<'_>,
        owner: Consumer,
        extent: PhysicalRange,
    ) -> Result<&'a Mark, Error> {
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
        held: &mut CellTurn<'_>,
        owner: Consumer,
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
        held: &mut CellTurn<'_>,
        owner: Consumer,
        extent: PhysicalRange,
        old: Rights,
        replacement: Option<&Hint>,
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
        held: &mut CellTurn<'_>,
        owner: Consumer,
        extent: PhysicalRange,
    ) -> Result<(), Error> {
        self.original_locked(held, owner, extent)?;
        held.state.general_mut()?.grips.narrow(self.grip.key)
    }

    fn check_pair(
        &self,
        held: &mut CellTurn<'_>,
        owner: Consumer,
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

    fn settle(&self, held: &mut CellTurn<'_>) {
        let key = self.grip.position(held).expect("validated Cell");
        let store = held
            .state
            .general_mut()
            .expect("validated general access store");
        store.grips.settle(key);
    }

    /// Settle the old access after the consumer installs its replacement.
    pub(crate) fn settle_replaced(
        &self,
        held: &mut CellTurn<'_>,
        owner: Consumer,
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
        held: &mut CellTurn<'_>,
        owner: Consumer,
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
