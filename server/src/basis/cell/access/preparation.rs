//! Prepaid receiver of one revocable ordinary access preparation.
use super::super::{
    AccessId, CellAccess, CellId, CellOrigin, CellRef, CellSlot, Error, OrdinaryMaterial,
    TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace, fmt, ptr,
};
use super::{AccessRequest, Audience, CellPermit};
use crate::basis::pend::{HOLDING_TURNS, HoldingAccess};
use limen_treaty::model::ByteRange;

/// Exact authority installation used by an unaccepted preparation.
/// This retains no additional holding or accepted-use registration.
#[derive(Clone, Copy)]
pub enum PreparationSource {
    Origin(&'static CellOrigin),
    Holding(HoldingAccess<CellPermit>),
}

impl PartialEq for PreparationSource {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Origin(a), Self::Origin(b)) => ptr::eq(a, b),
            (Self::Holding(a), Self::Holding(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for PreparationSource {}

impl fmt::Debug for PreparationSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Origin(origin) => f
                .debug_tuple("Origin")
                .field(&ptr::from_ref(origin))
                .finish(),
            Self::Holding(holding) => f.debug_tuple("Holding").field(&holding.pend_id()).finish(),
        }
    }
}

impl From<&'static CellOrigin> for PreparationSource {
    fn from(origin: &'static CellOrigin) -> Self {
        Self::Origin(origin)
    }
}

impl From<HoldingAccess<CellPermit>> for PreparationSource {
    fn from(holding: HoldingAccess<CellPermit>) -> Self {
        Self::Holding(holding)
    }
}

impl PreparationSource {
    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        match self {
            Self::Origin(origin) => {
                plan.insert(&origin.0).expect("original Cell holding");
                Ok(())
            }
            Self::Holding(holding) => Ok(holding.plan(plan)?),
        }
    }

    pub(in crate::basis::cell) fn check(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellId,
        slot: &'static CellSlot,
        range: ByteRange,
        request: AccessRequest,
    ) -> Result<(), Error> {
        let permit = match self {
            Self::Origin(origin) => {
                let state = held.access(&origin.0).ok_or(Error::Scope)?;
                let original = CellOrigin::original(state, cell)?;
                if !ptr::eq(original.cell.slot(), slot) {
                    return Err(Error::Scope);
                }
                original.holding.resolve()?
            }
            Self::Holding(holding) => holding.resolve(held)?.narrow(range, request)?,
        };
        if permit.cell.id() != cell
            || !ptr::eq(permit.cell.slot(), slot)
            || !permit.range.covers(range)
            || !permit.rights.covers(request.rights)
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

pub(in crate::basis::cell) struct Preparation {
    pub(in crate::basis::cell) audience: Option<Audience>,
    pub(in crate::basis::cell) slot: &'static CellSlot,
    pub(in crate::basis::cell) source: PreparationSource,
    pub(in crate::basis::cell) access: CellAccess,
}

/// Actual durable receiving position for one ordinary prepared access. The
/// original Cell and this receiver jointly publish and cancel its linear
/// credential. An AccessId returned to an observer is not that credential.
pub struct AccessPreparation(pub(in crate::basis::cell) TurnLock<Option<Preparation>>);

impl AccessPreparation {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    /// Prepare from the original shared physical holding. The receiver
    /// records the precise audience; acceptance joins the actual consumer.
    pub fn prepare(
        &'static self,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        request: AccessRequest,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        if !matches!(
            request.audience,
            Some(Audience::Direct(_) | Audience::Context(_))
        ) {
            return Err(Error::Access);
        }
        let mut discovery = TurnWorkspace::<HOLDING_TURNS>::new();
        let mut plan = discovery.plan();
        source.plan(&mut plan)?;
        let cell = plan.acquire(mode, |held| source.resolve(held).map(|permit| permit.cell))??;
        let mut workspace = TurnWorkspace::<{ 2 + HOLDING_TURNS }>::new();
        let mut plan = workspace.plan();
        self.plan_shared(&mut plan, cell, source)?;
        plan.acquire(mode, |held| {
            self.prepare_shared(held, cell, range, request, source)
        })?
    }

    pub(in crate::basis) fn plan_shared(
        &'static self,
        plan: &mut TurnPlan<'_, '_>,
        cell: CellRef,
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
        cell: CellRef,
        range: ByteRange,
        request: AccessRequest,
        source: HoldingAccess<CellPermit>,
    ) -> Result<AccessId, Error> {
        if !matches!(
            request.audience,
            Some(Audience::Direct(_) | Audience::Context(_))
        ) {
            return Err(Error::Access);
        }
        self.prepare_locked(
            held,
            cell,
            range,
            request,
            PreparationSource::Holding(source),
        )
    }

    /// The same physical preparation and receiver commit for all sources.
    pub(in crate::basis::cell) fn prepare_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        expected: CellRef,
        range: ByteRange,
        request: AccessRequest,
        source: PreparationSource,
    ) -> Result<AccessId, Error> {
        if matches!(request.audience, Some(Audience::Maintenance { .. })) {
            return Err(Error::Access);
        }
        if held.access(&self.0).ok_or(Error::Scope)?.is_some() {
            return Err(Error::Occupied);
        }
        let slot = expected.slot();
        let id = expected.id();
        source.check(held, id, slot, range, request)?;
        expected.check_open(held)?;
        let access = {
            let mut locked = slot.locked(held);
            let ordinary = expected.state(&mut locked)?.ordinary_mut()?;
            if !matches!(ordinary.record()?.storage, OrdinaryMaterial::Retained(_)) {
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
            audience: request.audience,
            access,
        });
        Ok(id)
    }

    pub fn observe(&self) -> Result<Option<AccessId>, Error> {
        Ok(self
            .0
            .acquire(|state| state.as_ref().map(|p| p.access.id))?)
    }

    /// Cancel only the exact unaccepted preparation. Revocation and release
    /// of its source holding cannot invalidate this settlement path.
    pub fn cancel(&self, id: AccessId, mode: TurnMode) -> Result<(), Error> {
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

impl Default for AccessPreparation {
    fn default() -> Self {
        Self::new()
    }
}
