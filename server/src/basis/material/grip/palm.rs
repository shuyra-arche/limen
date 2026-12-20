//! Prepaid receiver of one revocable general access preparation.
use super::{Audience, Id, Spec};
use crate::basis::material::{
    CellLocator, CellPermit, Error, GeneralMaterial, Grip, TurnAccess, TurnLock, TurnMode,
    TurnPlan, TurnWorkspace,
};
use crate::basis::pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess};
use metal::model::ByteRange;

/// Actual durable receiving position for one general prepared access. The
/// original Cell and this receiver jointly publish and cancel its linear
/// credential. The Cell's Mark retains the exact source locator.
/// An observed Id grants no right to adopt the preparation.
pub struct Palm(pub(super) TurnLock<Option<(Grip, Audience)>>);

impl Palm {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    /// Prepare from the original shared physical holding. The receiver
    /// records the precise audience; acceptance joins the actual consumer.
    pub fn prepare(
        &'static self,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: Spec,
        mode: TurnMode,
    ) -> Result<Id, Error> {
        if !matches!(
            request.audience,
            Some(Audience::Direct(_) | Audience::Deck(_))
        ) {
            return Err(Error::Access);
        }
        let mut discovery = TurnWorkspace::<HOLDING_TURNS>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = discovery.plan_with_pins(&mut pins);
        source.plan(&mut plan)?;
        let cell = plan.acquire(mode, |held| source.resolve(held).map(|permit| permit.cell))??;
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut pins = [const { None }; HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.plan_shared(&mut plan, cell, source)?;
        plan.acquire(mode, |held| {
            self.prepare_shared(held, cell, range, request, source)
        })?
    }

    pub(in crate::basis) fn plan_shared(
        &'static self,
        plan: &mut TurnPlan<'_, '_>,
        cell: CellLocator,
        source: HoldingAccess<CellPermit>,
    ) -> Result<(), Error> {
        cell.slot().plan(plan);
        plan.insert(&self.0).expect("original access receiver");
        Ok(source.plan(plan)?)
    }

    /// The caller's logical selection and the original physical holding
    /// are protected in this same Turn.
    pub(in crate::basis) fn prepare_shared(
        &'static self,
        held: &mut TurnAccess<'_>,
        cell: CellLocator,
        range: ByteRange,
        request: Spec,
        source: HoldingAccess<CellPermit>,
    ) -> Result<Id, Error> {
        let audience = match request.audience {
            Some(audience @ (Audience::Direct(_) | Audience::Deck(_))) => audience,
            _ => return Err(Error::Access),
        };
        if held.access(&self.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let slot = cell.slot();
        let id = cell.id();
        source.check_access(held, id, slot, range, request)?;
        cell.check_open(held)?;
        let key = {
            let mut locked = slot.locked(held);
            let general = cell.state(&mut locked)?.general_mut()?;
            if !matches!(
                (&general.record()?.storage, audience),
                (GeneralMaterial::Retained(_), _) | (GeneralMaterial::Unmapped, Audience::Deck(_))
            ) {
                return Err(Error::Access);
            }
            general.grips.prepare(range, request.rights, self, source)?
        };
        let grip = Grip {
            slot,
            generation: id.generation,
            key,
        };
        let id = grip.id();
        *held.access(&self.0).expect("original access receiver") = Some((grip, audience));
        Ok(id)
    }

    // Discovery drops protection before joining the Cell. Recheck the
    // full identity on every visit, including after reuse of this Palm.
    pub(super) fn lookup(
        state: &Option<(Grip, Audience)>,
        id: Id,
    ) -> Result<&(Grip, Audience), Error> {
        state
            .as_ref()
            .filter(|(grip, _)| grip.id() == id)
            .ok_or(Error::Scope)
    }

    pub fn observe(&self) -> Result<Option<Id>, Error> {
        Ok(self
            .0
            .acquire(|state| state.as_ref().map(|(grip, _)| grip.id()))?)
    }

    /// Cancel only the exact unaccepted preparation. Revocation and release
    /// of its source holding cannot invalidate this settlement path.
    pub fn cancel(&self, id: Id, mode: TurnMode) -> Result<(), Error> {
        let slot = self
            .0
            .acquire(|state| Self::lookup(state, id).map(|(grip, _)| grip.slot))??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original access receiver");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (preparation, locked) = slot.together(held, &self.0);
            let (original, _) = Self::lookup(preparation, id)?;
            let key = original.position(&locked)?;
            let slot = locked.state.general_mut()?;
            slot.record()?;
            slot.grips.cancel(key, self)?;
            *preparation = None;
            Ok(())
        })?
    }
}

impl Default for Palm {
    fn default() -> Self {
        Self::new()
    }
}
