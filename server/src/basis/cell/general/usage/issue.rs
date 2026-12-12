//! Prepaid receiver of one revocable ordinary access preparation.
use crate::basis::cell::{Audience, CellPermit, UseRequest};
use crate::basis::cell::{
    CellLocator, CellStorage, Error, GeneralMaterial, TurnAccess, TurnLock, TurnMode, TurnPlan,
    TurnWorkspace, Use, UseId,
};
use crate::basis::pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess};
use metal::model::ByteRange;

pub(in crate::basis::cell) struct Preparation {
    pub(in crate::basis::cell) audience: Audience,
    pub(in crate::basis::cell) slot: &'static CellStorage,
    pub(in crate::basis::cell) source: HoldingAccess<CellPermit>,
    pub(in crate::basis::cell) access: Use,
}

/// Actual durable receiving position for one ordinary prepared access. The
/// original Cell and this receiver jointly publish and cancel its linear
/// credential. An UseId returned to an observer is not that credential.
pub struct UseReceiver(pub(in crate::basis::cell) TurnLock<Option<Preparation>>);

impl UseReceiver {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    /// Prepare from the original shared physical holding. The receiver
    /// records the precise audience; acceptance joins the actual consumer.
    pub fn prepare(
        &'static self,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: UseRequest,
        mode: TurnMode,
    ) -> Result<UseId, Error> {
        if !matches!(
            request.audience,
            Some(Audience::Direct(_) | Audience::Context(_))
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
        request: UseRequest,
        source: HoldingAccess<CellPermit>,
    ) -> Result<UseId, Error> {
        let audience = match request.audience {
            Some(audience @ (Audience::Direct(_) | Audience::Context(_))) => audience,
            _ => return Err(Error::Access),
        };
        if held.access(&self.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let slot = cell.slot();
        let id = cell.id();
        source.check_access(held, id, slot, range, request)?;
        cell.check_open(held)?;
        let access = {
            let mut locked = slot.locked(held);
            let ordinary = cell.state(&mut locked)?.ordinary_mut()?;
            if !matches!(
                (&ordinary.record()?.storage, audience),
                (GeneralMaterial::Retained(_), _)
                    | (GeneralMaterial::Unmapped, Audience::Context(_))
            ) {
                return Err(Error::Access);
            }
            ordinary
                .accesses
                .prepare(id, range, request.rights, self, source)?
        };
        let id = access.id;
        *held.access(&self.0).expect("original access receiver") = Some(Preparation {
            slot,
            source,
            audience,
            access,
        });
        Ok(id)
    }

    pub fn observe(&self) -> Result<Option<UseId>, Error> {
        Ok(self
            .0
            .acquire(|state| state.as_ref().map(|p| p.access.id))?)
    }

    /// Cancel only the exact unaccepted preparation. Revocation and release
    /// of its source holding cannot invalidate this settlement path.
    pub fn cancel(&self, id: UseId, mode: TurnMode) -> Result<(), Error> {
        let slot = self.0.acquire(|state| {
            state
                .as_ref()
                .filter(|p| p.access.id == id)
                .map(|p| p.slot)
                .ok_or(Error::Scope)
        })??;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("original access receiver");
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let (preparation, locked) = slot.together(held, &self.0);
            let original = preparation
                .as_ref()
                .filter(|p| p.access.id == id)
                .ok_or(Error::Scope)?;
            let cell = id.0.scope();
            let state = locked.state;
            if !core::ptr::eq(slot, original.slot)
                || cell.slot != core::ptr::from_ref(slot).addr()
                || state.generation != Some(cell.generation)
            {
                return Err(Error::Scope);
            }
            let slot = state.ordinary_mut()?;
            slot.record()?;
            slot.accesses.cancel(&original.access, self)?;
            *preparation = None;
            Ok(())
        })?
    }
}

impl Default for UseReceiver {
    fn default() -> Self {
        Self::new()
    }
}
