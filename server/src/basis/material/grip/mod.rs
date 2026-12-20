//! A Grip follows one physical registration from its Palm to a consumer.
//! The Cell keeps the endpoint needed for cancellation or withdrawal.
//! Care has a separately prepaid position outside ordinary exclusivity.
use super::{
    ByteRange, CellId, CellLocator, CellPermit, CellStorage, CellTurn, Error, GeneralMaterial,
    Generation, Key, TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace, pend, ptr,
};
use crate::basis::pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess};

mod access;
mod audience;
mod book;
mod scan;

pub(crate) use access::{Access, Hint};
pub(crate) use audience::Audience;
pub use audience::Spec;
pub(super) use book::Book;
pub use book::Pool;
use book::{Mark, Owner};
pub use scan::{Scan, Step};

/// Identifies one registered use in an exact Cell instance, not a permit
/// or the identity of the owner that consumes the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Id(pub(in crate::basis::material) Key<CellId>);

// A retention boundary can already name the original Cell (a Care
// round or the current access of a View). Keep the complete local key
// only after checking that exact instance, including its generation.
impl CellId {
    pub(in crate::basis) fn position(self, access: Id) -> Option<Key<()>> {
        (access.cell() == self).then_some(access.0.local())
    }

    pub(in crate::basis) fn access(self, position: Key<()>) -> Id {
        Id(position.in_scope(self))
    }
}

impl Id {
    pub(crate) fn cell(self) -> CellId {
        self.0.scope()
    }

    pub(crate) fn consumer<T: 'static>(self) -> Consumer {
        let cell = self.cell();
        Consumer::new::<T>(
            cell.slot,
            cell.generation,
            self.0.slot(),
            self.0.generation(),
        )
    }
}

/// Exact generational location of the original consumer's accepted effect.
/// The consumer and the Pend registration name the same target. The
/// owner's type, scope and both generations are checked on recovery.
pub type Consumer = pend::UseTarget;

/// The one non-copyable registration. Its original position is checked
/// against both generations whenever a holder uses the local key.
#[must_use]
pub(crate) struct Grip {
    slot: &'static CellStorage,
    generation: Generation,
    key: Key<()>,
}

impl Grip {
    fn id(&self) -> Id {
        Id(self.key.in_scope(self.slot.identity(self.generation)))
    }

    fn position(&self, held: &CellTurn<'_>) -> Result<Key<()>, Error> {
        if !ptr::eq(self.slot, held.slot) || held.state.generation != Some(self.generation) {
            return Err(Error::Scope);
        }
        Ok(self.key)
    }
}

/// Actual durable receiving position for one general prepared access. The
/// original Cell and this receiver jointly publish and cancel its linear
/// credential. The Cell's Mark retains the exact source locator.
/// An observed Id grants no right to adopt the preparation.
pub struct Palm(TurnLock<Option<(Grip, Audience)>>);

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
        let key = {
            let mut locked = slot.locked(held);
            let general = cell.open_general(&mut locked)?;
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
    fn lookup(state: &Option<(Grip, Audience)>, id: Id) -> Result<&(Grip, Audience), Error> {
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
