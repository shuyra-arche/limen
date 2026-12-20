//! Original participant custody and prepaid outcome of a maintenance receiver.
mod effect;

use crate::utils::identity::treaty::{Key, Outcome};
use effect::{COMPLETED, READY};

use core::{
    array,
    sync::atomic::{
        AtomicU8,
        Ordering::{Acquire, Relaxed},
    },
};

use crate::basis::care::{CareControl, CareCopy, CareZero};
use crate::basis::hold::{Error, Flat, HeldAt, data::Boundary};
use crate::{
    basis::{
        care::CareId,
        material::{
            CellLocator, Rights,
            care::usage::{self, Access, AccessSpec, ReceiverId},
            grip,
        },
        pend::{self, Registration},
    },
    utils::sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    },
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Side<P = AccessSpec> {
    pub(super) slot: HeldAt,
    pub(super) physical: P,
}

impl Side {
    fn boundary(&self, after: Option<grip::Id>) -> Boundary {
        Boundary {
            held: self.slot,
            maintenance: self.physical.round,
            after,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CareOutcome {
    Cancelled,
    Completed,
}

/// The actual Flat receiver and its original recovery entry.
#[derive(Clone, Copy)]
pub enum CareReceiver {
    Zero(&'static CareZero),
    Copy(&'static CareCopy),
}

impl From<&'static CareZero> for CareReceiver {
    fn from(receiver: &'static CareZero) -> Self {
        Self::Zero(receiver)
    }
}

impl From<&'static CareCopy> for CareReceiver {
    fn from(receiver: &'static CareCopy) -> Self {
        Self::Copy(receiver)
    }
}

impl CareReceiver {
    // The receiver fixes both arity and order. A caller cannot supply
    // a second list of rights that disagrees with the physical operation.
    fn rights(self, index: usize) -> Rights {
        match (self, index) {
            (Self::Copy(_), 0) => Rights::READ,
            (Self::Copy(_), 1) | (Self::Zero(_), 0) => Rights::WRITE,
            _ => unreachable!("original maintenance side"),
        }
    }

    // Cell compares this stable nonzero receiver address with its original round
    // and grip::Id. Recovery takes the actual reference from the checked Slot.
    pub(in crate::basis) fn id(self) -> ReceiverId {
        match self {
            Self::Zero(receiver) => ReceiverId::of(receiver),
            Self::Copy(receiver) => ReceiverId::of(receiver),
        }
    }

    /// Advance a shared physical registration through its original receiver.
    /// A revoke does not discard an accepted operation or its material.
    ///
    /// # Safety
    /// Preserve the original coherent RAM and exclusion contract of advance().
    pub unsafe fn advance_revocation(
        self,
        sweep: &pend::Sweep,
        mode: TurnMode,
    ) -> Result<bool, Error> {
        match sweep.discover(mode)? {
            pend::Discovery::Settled => Ok(true),
            pend::Discovery::Progress | pend::Discovery::Scanned => Ok(false),
            pend::Discovery::Use(edge) => {
                let access = match self {
                    Self::Zero(receiver) => receiver.access_for_registration(edge)?,
                    Self::Copy(receiver) => receiver.access_for_registration(edge)?,
                };
                if let Some(access) = access {
                    unsafe { self.advance(access, mode) }?;
                } else {
                    let mut workspace = TurnWorkspace::<1>::new();
                    let mut pins = [const { None }; 1];
                    let mut plan = workspace.plan_with_pins(&mut pins);
                    edge.plan_branch(&mut plan)?;
                    if plan.acquire(mode, |held| edge.check_handoff(held))?? {
                        return Err(Error::Scope);
                    }
                }
                Ok(false)
            }
        }
    }

    /// Cancel an original preparation or finish an already completed effect.
    /// An accepted effect still waiting or executing retains its material.
    pub fn recover(self, access: grip::Id, mode: TurnMode) -> Result<CareOutcome, Error> {
        match self {
            Self::Zero(receiver) => receiver.recover::<5>(access, mode),
            Self::Copy(receiver) => receiver.recover::<9>(access, mode),
        }
    }

    /// Advance the original operation from either of its registered sides.
    ///
    /// # Safety
    /// The caller preserves the originally admitted coherent RAM mapping
    /// and exclusion for the entire effect. This may perform the accepted
    /// byte operation if no other executor has started it.
    pub unsafe fn advance(self, access: grip::Id, mode: TurnMode) -> Result<CareOutcome, Error> {
        match self.recover(access, mode) {
            Err(Error::Acquire(TurnAcquireError::Busy)) => {}
            result => return result,
        }
        match self {
            Self::Zero(receiver) => unsafe { receiver.clear(access)? },
            Self::Copy(receiver) => {
                let pair = receiver.original_pair(access)?;
                unsafe { receiver.copy(pair)? };
            }
        }
        self.recover(access, mode)
    }
}

impl PartialEq for CareReceiver {
    fn eq(&self, other: &Self) -> bool {
        self.id() == other.id()
    }
}

impl Eq for CareReceiver {}

// A round supplies the original Cell. The stored local key therefore
// suffices for replay even after the Slot and Cell have both been reused.
pub(super) type History = Side<(CareId, Key<()>)>;

impl History {
    fn access(self) -> grip::Id {
        self.physical.0.access(self.physical.1)
    }
}

// An active receiver owns requests and possibly the entire set of mappings.
// Its terminal result retains only the original identities and outcome.
type Position<const N: usize> = Outcome<([HeldAt; N], Access<N>), ([History; N], CareOutcome)>;

// This observation only selects the original locks. Under them, recheck
// both the ordered identities and the presence of every registration.
struct Settlement<const N: usize> {
    sides: [History; N],
    registrations: Option<[Registration; N]>,
}

impl<const N: usize> Settlement<N> {
    fn ids(&self) -> [grip::Id; N] {
        self.sides.map(History::access)
    }
}

impl<const N: usize> Position<N> {
    fn settlement(&self) -> Result<Settlement<N>, Error> {
        let (slots, access) = self.pending().ok_or(Error::Gone)?;
        Ok(Settlement {
            sides: array::from_fn(|i| Side {
                slot: slots[i],
                physical: access.history(i),
            }),
            registrations: access.registrations(),
        })
    }

    fn result_for(&self, ids: [grip::Id; N]) -> Option<CareOutcome> {
        let (original, outcome) = self.ready()?;
        (original.map(History::access) == ids).then_some(*outcome)
    }

    fn replay(
        &self,
        ids: [grip::Id; N],
        outcome: CareOutcome,
        matches: impl FnOnce([History; N]) -> bool,
    ) -> Result<bool, Error> {
        let Some((original, saved)) = self.ready() else {
            return Ok(false);
        };
        if original.map(History::access) != ids {
            return Ok(false);
        }
        if !matches(*original) {
            return Err(Error::Scope);
        }
        if *saved != outcome {
            return Err(Error::Conflict);
        }
        Ok(true)
    }
}

/// The ordinary ownership transition and independent physical execution word.
pub struct Receiver<const N: usize> {
    position: TurnLock<Position<N>>,
    effect: AtomicU8,
}

impl<const N: usize> Default for Receiver<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Receiver<N> {
    pub const fn new() -> Self {
        Self {
            position: TurnLock::new(Position::Vacant),
            effect: AtomicU8::new(READY),
        }
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.position)
            .expect("original maintenance receiver");
    }

    fn position<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut Position<N> {
        held.access(&self.position)
            .expect("original maintenance receiver")
    }

    pub(super) fn prepare_held<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
        flats: [&Flat; N],
        sides: &[Side; N],
        after: [Option<grip::Id>; N],
        cells: [CellLocator; N],
    ) -> Result<[grip::Id; N], Error>
    where
        CareReceiver: From<&'static Self>,
    {
        let receiver = CareReceiver::from(self);
        // Preflight every logical boundary before checking physical access.
        // No content is cancelled until every Cell has admitted its side.
        let boundaries = array::from_fn::<_, N, _>(|i| sides[i].boundary(after[i]));
        let mut cancellations = [const { None }; N];
        for index in 0..N {
            cancellations[index] =
                flats[index].plan_content_access_locked(held, boundaries[index])?;
        }
        if sides
            .windows(2)
            .any(|pair| pair[0].physical.range.length() != pair[1].physical.range.length())
        {
            return Err(Error::Scope);
        }
        if !matches!(self.position(held), Position::Vacant) {
            return Err(Error::Conflict);
        }
        usage::check_distinct(&cells)?;
        let mut plans = [const { None }; N];
        for (index, (side, cell)) in sides.iter().zip(cells).enumerate() {
            side.slot.check_receiver(held, cell, None)?;
            plans[index] = Some(cell.plan_access(
                held,
                side.physical,
                after[index],
                receiver.rights(index),
                receiver.id(),
            )?);
        }
        let access = Access::publish(
            held,
            cells,
            plans.map(|plan| plan.expect("preflighted Cell")),
        );
        let slots = sides.each_ref().map(|side| side.slot);
        for slot in slots {
            slot.attach_receiver(held, receiver);
        }
        let ids = access.ids();
        self.effect.store(READY, Relaxed);
        *self.position(held) = Position::Pending((slots, access));
        for ((flat, boundary), cancellation) in flats.into_iter().zip(boundaries).zip(cancellations)
        {
            flat.publish_content_access_locked(held, boundary, cancellation);
        }
        Ok(ids)
    }

    pub(super) fn active_ids(&self) -> Result<Option<[grip::Id; N]>, Error> {
        Ok(self
            .position
            .acquire(|position| position.pending().map(|(_, access)| access.ids()))?)
    }

    pub(super) fn original_operation(&self, access: grip::Id) -> Result<[grip::Id; N], Error> {
        self.position.acquire(|position| {
            let ids = match position {
                Position::Ready((original, _)) => original.map(History::access),
                _ => position.pending().ok_or(Error::Gone)?.1.ids(),
            };
            ids.contains(&access).then_some(ids).ok_or(Error::Scope)
        })?
    }

    pub(super) fn original_sides(
        &self,
        uses: [grip::Id; N],
        controls: &[CareControl; N],
    ) -> Result<[Side; N], Error> {
        self.position.acquire(|position| {
            let (slots, access) = position.pending().ok_or(Error::Gone)?;
            if access.ids() != uses {
                return Err(Error::Scope);
            }
            let sides: [Side; N] = array::from_fn(|index| Side {
                slot: slots[index],
                physical: access.spec(index),
            });
            if sides
                .iter()
                .zip(controls)
                .any(|(side, control)| side.physical.control != control.identity())
            {
                return Err(Error::Scope);
            }
            Ok(sides)
        })?
    }

    fn access_for_registration(&self, original: Registration) -> Result<Option<grip::Id>, Error> {
        Ok(self.position.acquire(|position| {
            let (_, access) = position.pending()?;
            let registrations = access.registrations()?;
            let index = registrations.iter().position(|edge| *edge == original)?;
            Some(access.ids()[index])
        })?)
    }

    pub(super) fn outcome(&self, uses: [grip::Id; N]) -> Result<Option<CareOutcome>, Error> {
        Ok(self
            .position
            .acquire(|position| position.result_for(uses))?)
    }

    pub(super) fn forget(&self, uses: [grip::Id; N]) -> Result<(), Error> {
        self.position.acquire(|position| {
            position.result_for(uses).ok_or(Error::Scope)?;
            assert!(position.forget(|_| None));
            Ok(())
        })?
    }

    pub(super) fn accept_held(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        uses: [grip::Id; N],
    ) -> Result<(), Error>
    where
        CareReceiver: From<&'static Self>,
    {
        let receiver = CareReceiver::from(self);
        let (slots, access) = self.position(held).pending().ok_or(Error::Gone)?;
        if access.ids() != uses {
            return Err(Error::Scope);
        }
        if access.has_material() {
            return Err(Error::Conflict);
        }
        for (slot, cell) in (*slots).into_iter().zip(cells) {
            slot.check_receiver(held, cell, Some(receiver))?;
        }

        // TurnAccess cannot lend the receiver and its Cells simultaneously.
        // Restore the same requests before leaving this Turn on either path.
        let (slots, mut access) = self
            .position(held)
            .take_pending()
            .expect("checked receiver");
        let rights = array::from_fn(|i| receiver.rights(i));
        let result = access.accept_all(held, cells, receiver.id(), rights);
        *self.position(held) = Position::Pending((slots, access));
        Ok(result?)
    }
}

impl<const N: usize> Receiver<N>
where
    CareReceiver: From<&'static Self>,
{
    /// Settle an explicit cancel or finish using only the original
    /// receiver boundaries. Admission authority is not required to end
    /// an effect, and replay still names the exact original operation.
    pub(in crate::basis::care) fn settle<const TURNS: usize>(
        &'static self,
        uses: [grip::Id; N],
        outcome: CareOutcome,
        mode: TurnMode,
        matches: impl Fn([History; N]) -> bool,
    ) -> Result<(), Error> {
        let original = self.position.acquire(|position| {
            if position.replay(uses, outcome, &matches)? {
                return Ok(None);
            }
            let original = position.settlement()?;
            if original.ids() != uses || !matches(original.sides) {
                return Err(Error::Scope);
            }
            Ok(Some(original))
        })??;
        let Some(original) = original else {
            return Ok(());
        };
        let attempt = self.settle_observed::<TURNS>(&original, outcome, mode);
        // The observed participants may already have retired.
        if attempt.is_err()
            && self
                .position
                .acquire(|position| position.replay(uses, outcome, matches))??
        {
            return Ok(());
        }
        attempt
    }

    // Collect only the receiver, exact original Slot/Cell pairs and
    // retained physical branches. No admission chain or copied byte grant
    // enters this settlement frame.
    #[inline(never)]
    fn settle_observed<const TURNS: usize>(
        &'static self,
        original: &Settlement<N>,
        outcome: CareOutcome,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut candidates = [None; N];
        for (candidate, side) in candidates.iter_mut().zip(original.sides) {
            *candidate = Some(side.slot.discover()?);
        }
        let candidates = candidates.map(|candidate| candidate.expect("one original plan per side"));
        let mut work = TurnWorkspace::<TURNS>::new();
        let mut pins = [const { None }; N];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        for registration in original.registrations.into_iter().flatten() {
            registration.plan_retirement(&mut plan)?;
        }
        for candidate in candidates {
            candidate.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            let cells = candidates.map(|candidate| candidate.reference());
            self.settle_locked(held, cells, original, outcome)
        })?
    }

    fn settle_locked(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        original: &Settlement<N>,
        outcome: CareOutcome,
    ) -> Result<(), Error> {
        let position = self.position(held);
        if let Some(saved) = position.result_for(original.ids()) {
            return if saved == outcome {
                Ok(())
            } else {
                Err(Error::Conflict)
            };
        }
        let current = position.settlement()?;
        if current.sides != original.sides {
            return Err(Error::Scope);
        }
        if current.registrations != original.registrations {
            return Err(TurnAcquireError::Busy.into());
        }
        match (current.registrations, outcome) {
            (None, CareOutcome::Cancelled) => {}
            (Some(_), CareOutcome::Completed) if self.effect.load(Acquire) == COMPLETED => {}
            _ => return Err(Error::Conflict),
        }
        let receiver = CareReceiver::from(self);
        for (side, cell) in current.sides.into_iter().zip(cells) {
            side.slot.check_receiver(held, cell, Some(receiver))?;
        }
        let (slots, mut access) = self
            .position(held)
            .take_pending()
            .expect("checked receiver");
        let result = match outcome {
            CareOutcome::Cancelled => access.cancel_all(held, cells, receiver.id()),
            // SAFETY: the Acquire above observed this exact effect's final write.
            CareOutcome::Completed => unsafe { access.finish_all(held, cells, receiver.id()) },
        };
        if let Err(error) = result {
            *self.position(held) = Position::Pending((slots, access));
            return Err(error.into());
        }
        for slot in slots {
            slot.detach_receiver(held, receiver);
        }
        *self.position(held) = Position::Ready((current.sides, outcome));
        Ok(())
    }

    pub(in crate::basis::care) fn recover<const TURNS: usize>(
        &'static self,
        access: grip::Id,
        mode: TurnMode,
    ) -> Result<CareOutcome, Error> {
        let original = self.position.acquire(|position| {
            if let Position::Ready((sides, outcome)) = position {
                return if sides.iter().any(|side| side.access() == access) {
                    Ok(Err(*outcome))
                } else {
                    Err(Error::Scope)
                };
            }
            let original = position.settlement()?;
            if !original.ids().contains(&access) {
                return Err(Error::Scope);
            }
            if original.registrations.is_some() && self.effect.load(Acquire) != COMPLETED {
                return Err(TurnAcquireError::Busy.into());
            }
            Ok(Ok(original))
        })??;
        let original = match original {
            Ok(original) => original,
            Err(outcome) => return Ok(outcome),
        };
        let outcome = match original.registrations {
            None => CareOutcome::Cancelled,
            Some(_) => CareOutcome::Completed,
        };
        match self.settle_observed::<TURNS>(&original, outcome, mode) {
            Ok(()) => Ok(outcome),
            // Another recovery may have retired the original Slots
            // between observation and collection of the original Cells.
            Err(error) => self.outcome(original.ids()).ok().flatten().ok_or(error),
        }
    }
}
