//! Original participant custody and prepaid outcome of a maintenance receiver.
mod effect;
mod settlement;
use crate::utils::identity::treaty::Outcome;
use effect::{COMPLETED, READY};

use core::{
    array, mem,
    sync::atomic::{AtomicU8, Ordering::Relaxed},
};

use crate::basis::flat::care::{CareControl, CareCopy, CareZero};
use crate::basis::flat::{Error, Flat, HeldAt, data::Boundary, slot::reference::SlotLocator};
use crate::{
    basis::{
        cell::{
            CareId, CellLocator, Rights, UseId,
            care::usage::{self, AccessSpec, AdoptedUse, IssuedUse, ReceiverId},
        },
        pend::{self, Registration},
    },
    utils::sync::treaty::{
        TurnAccess, TurnAcquireError, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    },
};

impl SlotLocator {
    fn check_receiver(
        self,
        held: &mut TurnAccess<'_>,
        cell: CellLocator,
        expected: Option<CareReceiver>,
    ) -> Result<(), Error> {
        self.candidate(cell).cell(held)?;
        let binding = self.locked(held)?.care().ok_or(Error::Scope)?;
        if binding.receiver != expected {
            return Err(if expected.is_none() {
                Error::Conflict
            } else {
                Error::Scope
            });
        }
        Ok(())
    }

    fn attach_receiver(self, held: &mut TurnAccess<'_>, receiver: CareReceiver) {
        self.locked(held)
            .expect("preflighted Slot")
            .care_mut()
            .expect("preflighted maintenance")
            .attach(receiver);
    }

    fn detach_receiver(self, held: &mut TurnAccess<'_>, receiver: CareReceiver) {
        self.locked(held)
            .expect("preflighted Slot")
            .care_mut()
            .expect("preflighted maintenance")
            .detach(receiver);
    }
}

#[derive(Clone, Copy)]
pub(super) struct Side {
    pub(super) slot: SlotLocator,
    pub(super) physical: AccessSpec,
}

impl Side {
    fn boundary(&self, after: Option<UseId>) -> Boundary {
        Boundary {
            held: self.slot.at,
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
    // and UseId. Recovery takes the actual reference from the checked Slot.
    pub(in crate::basis::flat) fn id(self) -> ReceiverId {
        match self {
            Self::Zero(receiver) => ReceiverId::of(receiver),
            Self::Copy(receiver) => ReceiverId::of(receiver),
        }
    }

    /// Advance an exact shared physical Use through its actual receiver.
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
    pub fn recover(self, access: UseId, mode: TurnMode) -> Result<CareOutcome, Error> {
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
    pub unsafe fn advance(self, access: UseId, mode: TurnMode) -> Result<CareOutcome, Error> {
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

struct Work<T, const N: usize> {
    slots: [SlotLocator; N],
    uses: [T; N],
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct History<S = HeldAt> {
    pub(super) slot: S,
    pub(super) round: CareId,
    access: UseId,
}

#[derive(Clone, Copy)]
struct Receipt<const N: usize> {
    sides: [History; N],
    outcome: CareOutcome,
}

// An observation used only to collect the original settlement locks. A
// prepared operation has no registrations; an accepted operation has all
// of them. The final Turn still revalidates every original side.
struct Settlement<const N: usize> {
    sides: [History<SlotLocator>; N],
    registrations: Option<[Registration; N]>,
}

impl<const N: usize> Settlement<N> {
    fn ids(&self) -> [UseId; N] {
        self.sides.map(|side| side.access)
    }

    fn history(&self) -> [History; N] {
        self.sides.map(|side| History {
            slot: side.slot.at,
            round: side.round,
            access: side.access,
        })
    }
}

// The original UseIds already identify this position. The only observers
// are protected reads. The executor keeps its own independent effect word.
type Position<const N: usize> = Outcome<Access<N>, Receipt<N>>;

enum Access<const N: usize> {
    Prepared(Work<IssuedUse, N>),
    Accepted(Work<AdoptedUse, N>),
}

impl<const N: usize> Access<N> {
    fn ids(&self) -> [UseId; N] {
        match self {
            Self::Prepared(work) => work.uses.each_ref().map(IssuedUse::id),
            Self::Accepted(work) => work.uses.each_ref().map(AdoptedUse::id),
        }
    }

    fn sides(&self) -> [Side; N] {
        array::from_fn(|index| {
            let (slot, physical) = match self {
                Self::Prepared(work) => (work.slots[index], work.uses[index].spec()),
                Self::Accepted(work) => (work.slots[index], work.uses[index].spec()),
            };
            Side { slot, physical }
        })
    }

    fn settlement(&self) -> Settlement<N> {
        let sides = array::from_fn(|index| {
            let (slot, round, access) = match self {
                Self::Prepared(work) => (
                    work.slots[index],
                    work.uses[index].round(),
                    work.uses[index].id(),
                ),
                Self::Accepted(work) => (
                    work.slots[index],
                    work.uses[index].round(),
                    work.uses[index].id(),
                ),
            };
            History {
                slot,
                round,
                access,
            }
        });
        let registrations = match self {
            Self::Prepared(_) => None,
            Self::Accepted(work) => Some(work.uses.each_ref().map(AdoptedUse::registration)),
        };
        Settlement {
            sides,
            registrations,
        }
    }
}

impl<const N: usize> Receipt<N> {
    fn read(position: &Position<N>, uses: [UseId; N]) -> Option<Self> {
        match position {
            Position::Ready(receipt) if receipt.sides.map(|side| side.access) == uses => {
                Some(*receipt)
            }
            _ => None,
        }
    }

    fn replay(
        position: &Position<N>,
        uses: [UseId; N],
        outcome: CareOutcome,
        matches: impl FnOnce([History; N]) -> bool,
    ) -> Result<bool, Error> {
        let Some(receipt) = Self::read(position, uses) else {
            return Ok(false);
        };
        if !matches(receipt.sides) {
            return Err(Error::Scope);
        }
        if receipt.outcome != outcome {
            return Err(Error::Conflict);
        }
        Ok(true)
    }
}

/// The ordinary ownership transition and independent physical execution word.
pub struct Operation<const N: usize> {
    position: TurnLock<Position<N>>,
    effect: AtomicU8,
}

impl<const N: usize> Default for Operation<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> Operation<N> {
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

    pub(super) fn prepare<'held>(
        &'static self,
        held: &mut TurnAccess<'held>,
        flats: [&Flat; N],
        sides: &[Side; N],
        after: [Option<UseId>; N],
        cells: [CellLocator; N],
    ) -> Result<[UseId; N], Error>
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
        let mut plans = plans.into_iter();
        let uses = array::from_fn::<_, N, _>(|index| {
            let access = cells[index]
                .publish_access(held, plans.next().flatten().expect("preflighted Cell"));
            sides[index].slot.attach_receiver(held, receiver);
            access
        });
        let ids = uses.each_ref().map(IssuedUse::id);
        self.effect.store(READY, Relaxed);
        *self.position(held) = Position::Pending(Access::Prepared(Work {
            slots: sides.each_ref().map(|side| side.slot),
            uses,
        }));
        for ((flat, boundary), cancellation) in flats.into_iter().zip(boundaries).zip(cancellations)
        {
            flat.publish_content_access_locked(held, boundary, cancellation);
        }
        Ok(ids)
    }

    pub(super) fn active_ids(&self) -> Result<Option<[UseId; N]>, Error> {
        Ok(self
            .position
            .acquire(|position| position.pending().map(Access::ids))?)
    }

    pub(super) fn original_operation(&self, access: UseId) -> Result<[UseId; N], Error> {
        self.position.acquire(|position| {
            let ids = match position {
                Position::Ready(receipt) => receipt.sides.map(|side| side.access),
                _ => position.pending().ok_or(Error::Gone)?.ids(),
            };
            ids.contains(&access).then_some(ids).ok_or(Error::Scope)
        })?
    }

    pub(super) fn original_sides(
        &self,
        uses: [UseId; N],
        controls: &[CareControl; N],
    ) -> Result<[Side; N], Error> {
        self.position.acquire(|position| {
            let access = position.pending().ok_or(Error::Gone)?;
            if access.ids() != uses {
                return Err(Error::Scope);
            }
            let sides = access.sides();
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

    fn access_for_registration(&self, original: Registration) -> Result<Option<UseId>, Error> {
        Ok(self.position.acquire(|position| match position {
            Position::Pending(Access::Accepted(work)) => work
                .uses
                .iter()
                .find(|access| access.registration() == original)
                .map(AdoptedUse::id),
            _ => None,
        })?)
    }

    pub(super) fn outcome(&self, uses: [UseId; N]) -> Result<Option<CareOutcome>, Error> {
        Ok(self
            .position
            .acquire(|position| Receipt::read(position, uses).map(|receipt| receipt.outcome))?)
    }

    pub(super) fn forget(&self, uses: [UseId; N]) -> Result<(), Error> {
        self.position.acquire(|position| {
            Receipt::read(position, uses).ok_or(Error::Scope)?;
            assert!(position.forget(|_| None));
            Ok(())
        })?
    }

    pub(super) fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        cells: [CellLocator; N],
        uses: [UseId; N],
    ) -> Result<(), Error>
    where
        CareReceiver: From<&'static Self>,
    {
        let receiver = CareReceiver::from(self);
        let position = self.position(held);
        let access = position.pending().ok_or(Error::Gone)?;
        if access.ids() != uses {
            return Err(Error::Scope);
        }
        let Access::Prepared(work) = access else {
            return Err(Error::Conflict);
        };
        let slots = work.slots;
        for (slot, cell) in slots.into_iter().zip(cells) {
            slot.check_receiver(held, cell, Some(receiver))?;
        }
        let Position::Pending(Access::Prepared(work)) =
            mem::replace(self.position(held), Position::Vacant)
        else {
            unreachable!("preflighted receiver");
        };
        let uses = match usage::accept_all(held, cells, work.uses) {
            Ok(uses) => uses,
            Err((error, uses)) => {
                // Custody only moved into this protected local operation.
                // Restore the original receiver before releasing its Turn.
                *self.position(held) = Position::Pending(Access::Prepared(Work {
                    slots: work.slots,
                    uses,
                }));
                return Err(error.into());
            }
        };
        *self.position(held) = Position::Pending(Access::Accepted(Work {
            slots: work.slots,
            uses,
        }));
        Ok(())
    }
}

impl Flat {
    /// Recover the original in-flight receiver through the Slot and check
    /// its registration with the Cell. An independent worker can settle it
    /// after either controller or the initiating caller disappears.
    pub fn maintenance_receiver(
        &self,
        expected: HeldAt,
        id: CareId,
        access: UseId,
        mode: TurnMode,
    ) -> Result<CareReceiver, Error> {
        self.with_slot(expected, mode, |held, cell| {
            let receiver = self
                .locked(held)?
                .original(expected)?
                .care()
                .and_then(|binding| binding.receiver)
                .ok_or(Error::Scope)?;
            cell.check_maintenance_receiver(held, id, access, receiver.id())?;
            Ok(receiver)
        })
    }
}
