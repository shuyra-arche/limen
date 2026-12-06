//! Independent physical custody for one queued or delivered Cell payload.

use core::ptr;

use crate::{
    basis::{
        cell::{CellPermit, CellSlot, InitializedCell},
        flat::{
            FlatPermit, FlatRetirement, FlatSlot, Phase,
            snapshot::{Placement, Snapshot},
        },
        pend::{self, PendLocator, PendPool, initial::Handle},
    },
    metal::{
        memory::allocator::treaty::{MappedStorage, Retired},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};
use limen_treaty::model::{ByteOffset, ByteRange};

use super::super::pend::{HOLDING_TURNS, HoldingAccess};
use super::{
    Bytes, Error, MessageId, Permit, Queue, ReservationId, Rights,
    queue::{Entry, Message},
};

/// A trusted, prepaid position that can outlive the Copy queue. The Flat,
/// Cell, grants and physical return have their original independent owners.
pub struct PayloadSlot {
    state: TurnLock<State>,
    placement: Placement,
    select: &'static PendPool<FlatPermit>,
    read: &'static PendPool<CellPermit>,
}

#[derive(Clone, Copy)]
pub(crate) struct PayloadRef {
    slot: &'static PayloadSlot,
    message: MessageId,
    length: usize,
}

impl PartialEq for PayloadRef {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.slot, other.slot) && self.message == other.message
    }
}
impl Eq for PayloadRef {}

#[derive(Clone, Copy)]
enum State {
    Vacant,
    Queued(PayloadRef, Snapshot),
    Delivered(PayloadRef, Snapshot, PublishedGrants),
    Retiring(PayloadRef, Snapshot),
}

#[derive(Clone, Copy)]
struct PublishedGrants {
    select: Option<PendLocator>,
    read: Option<PendLocator>,
}

impl PayloadSlot {
    pub const fn new(
        flat: &'static FlatSlot,
        cell: &'static CellSlot,
        retirement: &'static FlatRetirement,
        select: &'static PendPool<FlatPermit>,
        read: &'static PendPool<CellPermit>,
    ) -> Self {
        Self {
            state: TurnLock::new(State::Vacant),
            placement: Placement {
                flat,
                cell,
                retirement,
            },
            select,
            read,
        }
    }

    fn install(
        &'static self,
        held: &mut TurnAccess<'_>,
        authority: Handle,
        original: MessageId,
        initialized: &mut Option<InitializedCell>,
        length: usize,
    ) -> Result<PayloadRef, Error> {
        if !matches!(
            *held.access(&self.state).expect("original Payload slot"),
            State::Vacant
        ) {
            return Err(Error::Busy);
        }
        let snapshot = self
            .placement
            .publish(held, authority, initialized, length)?;
        let reference = PayloadRef {
            slot: self,
            message: original,
            length,
        };
        *held.access(&self.state).expect("preflighted Payload slot") =
            State::Queued(reference, snapshot);
        Ok(reference)
    }

    /// Advance one original retirement. Any returned physical token belongs
    /// in the caller's independent source return position.
    ///
    /// # Safety
    /// The caller provides durable return storage and preserves the original
    /// physical address relationship until that return is accepted.
    pub unsafe fn advance_retirement(
        &'static self,
        returned: &mut Option<Retired>,
        mode: TurnMode,
    ) -> Result<super::CloseProgress, Error> {
        let selected = self.state.acquire(|state| match *state {
            State::Vacant => Ok(None),
            State::Queued(..) => Err(Error::Busy),
            State::Delivered(original, ..) | State::Retiring(original, _) => Ok(Some(original)),
        })??;
        let Some(original) = selected else {
            return Ok(super::CloseProgress::Retired);
        };
        let snapshot = original.advance_grants(mode)?;
        let Some(snapshot) = snapshot else {
            return Ok(super::CloseProgress::Pending);
        };
        let flat = snapshot.flat();
        match flat.phase()? {
            Phase::Open => flat.begin_delete(snapshot.delete, mode)?,
            Phase::Shutting => {
                let receiver = snapshot.delete.receiver();
                if let Some(cell) = receiver.observe()? {
                    unsafe { receiver.retire(cell, returned, mode) }?;
                } else {
                    flat.advance_retirement(snapshot.delete, mode)?;
                }
            }
            Phase::Retired => {
                let receipt = snapshot.delete.receipt()?.ok_or(Error::Conflict)?;
                let mut work = TurnWorkspace::<4>::new();
                let mut plan = work.plan();
                original.plan(&mut plan);
                snapshot.cell.slot().plan(&mut plan);
                snapshot.delete.plan_acknowledgement(&mut plan);
                plan.acquire(mode, |held| {
                    if !matches!(*held.access(&self.state).expect("original Payload slot"), State::Retiring(found, _) if found == original) {
                        return Err(Error::Gone);
                    }
                    snapshot.delete.check_acknowledgement(held, receipt)?;
                    snapshot.cell.check_retired(held)?;
                    snapshot.delete.finish_acknowledgement(held);
                    *held.access(&self.state).expect("original Payload slot") = State::Vacant;
                    Ok::<_, Error>(())
                })??;
                return Ok(super::CloseProgress::Retired);
            }
            Phase::Vacant => return Err(Error::Gone),
        }
        Ok(super::CloseProgress::Pending)
    }
}

impl<const N: usize, D: Copy> Queue<N, D> {
    /// Fill an exclusive real allocation outside the joint Turn. The
    /// original message, Flat/Cell snapshot and retirement obligation then
    /// become visible together, even when the producer immediately exits.
    pub fn publish_payload(
        &self,
        reservation: ReservationId,
        producer: HoldingAccess<Permit>,
        source: Handle,
        material: MappedStorage<'static>,
        input: &[u8],
        target: &'static PayloadSlot,
        mode: TurnMode,
    ) -> Result<MessageId, (MappedStorage<'static>, Error)> {
        let snapshot = InitializedCell::copied(material, input)
            .map_err(|(material, error)| (material, error.into()))?;
        let mut pending = Some(snapshot);
        let result = (|| {
            let key = reservation.0;
            let mut work = TurnWorkspace::<{ 7 + HOLDING_TURNS }>::new();
            let mut pins = [const { None }; HOLDING_TURNS];
            let mut plan = work.plan_with_pins(&mut pins);
            plan.insert(&self.0).expect("original Copy queue");
            plan.insert(&target.state).expect("original Payload slot");
            producer.plan(&mut plan)?;
            target.placement.plan(&mut plan, source)?;
            plan.acquire(mode, |held| {
                producer.resolve(held)?.check(key.scope(), Rights::PUSH)?;
                let state = self.locked(held, key.scope())?;
                state.open()?;
                let position = state.position(key)?;
                if position.bytes != input.len()
                    || !matches!(position.entry, Entry::Reserved(found) if found == producer)
                {
                    return Err(Error::Conflict);
                }
                let message = MessageId(key);
                let reference = target.install(held, source, message, &mut pending, input.len())?;
                self.locked(held, key.scope())
                    .expect("protected queue")
                    .position(key)
                    .expect("preflighted slot")
                    .entry = Entry::Published(Message::Payload(reference));
                Ok(message)
            })?
        })();
        result.map_err(|error| (pending.expect("unpublished storage").into_material(), error))
    }

    /// Materialize the exact inline head into a separately funded Cell.
    /// A losing attempt returns the same unpublished backing allocation.
    pub fn promote(
        &self,
        message: MessageId,
        consumer: HoldingAccess<Permit>,
        source: Handle,
        material: MappedStorage<'static>,
        target: &'static PayloadSlot,
        mode: TurnMode,
    ) -> Result<(), (MappedStorage<'static>, Error)> {
        let original = message.0;
        let bytes = self.with_right(original.scope(), consumer, Rights::PULL, mode, |state| {
            state.open()?;
            if state.front(original.scope()) != Some(original) {
                return Err(Error::Busy);
            }
            match state.position(original)?.entry {
                Entry::Published(Message::Inline(bytes)) => Ok(bytes),
                _ => Err(Error::Conflict),
            }
        });
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(error) => return Err((material, error)),
        };
        let mut pending = Some(
            InitializedCell::copied(material, bytes.as_slice())
                .map_err(|(material, error)| (material, error.into()))?,
        );
        let result = (|| {
            let mut work = TurnWorkspace::<{ 7 + HOLDING_TURNS }>::new();
            let mut pins = [const { None }; HOLDING_TURNS];
            let mut plan = work.plan_with_pins(&mut pins);
            plan.insert(&self.0).expect("original Copy queue");
            plan.insert(&target.state).expect("original Payload slot");
            consumer.plan(&mut plan)?;
            target.placement.plan(&mut plan, source)?;
            plan.acquire(mode, |held| {
                consumer.resolve(held)?.check(original.scope(), Rights::PULL)?;
                let state = self.locked(held, original.scope())?;
                state.open()?;
                if state.front(original.scope()) != Some(original)
                    || !matches!(state.position(original)?.entry, Entry::Published(Message::Inline(found)) if found == bytes)
                {
                    return Err(Error::Conflict);
                }
                let payload = target.install(held, source, message, &mut pending, bytes.as_slice().len())?;
                self.locked(held, original.scope()).expect("protected queue")
                    .position(original).expect("preflighted head").entry = Entry::Published(Message::Payload(payload));
                Ok(())
            })?
        })();
        result.map_err(|error| (pending.expect("unpublished storage").into_material(), error))
    }
}

impl PayloadRef {
    pub(in crate::basis) fn length(self) -> usize {
        self.length
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.slot.state)
            .expect("original Payload slot");
    }

    pub(crate) fn plan_delivery(
        self,
        plan: &mut TurnPlan<'_, '_>,
        bytes: bool,
    ) -> Result<(), Error> {
        self.plan(plan);
        if bytes {
            self.discover()?.plan_read(plan);
        } else {
            self.slot.select.plan_publication(plan);
            self.slot.read.plan_publication(plan);
        }
        Ok(())
    }

    fn discover(self) -> Result<Snapshot, Error> {
        self.slot.state.acquire(|state| match *state {
            State::Queued(found, snapshot) | State::Delivered(found, snapshot, _)
                if found == self =>
            {
                Ok(snapshot)
            }
            _ => Err(Error::Gone),
        })?
    }

    fn queued(self, held: &mut TurnAccess<'_>) -> Result<Snapshot, Error> {
        match *held
            .access(&self.slot.state)
            .expect("original Payload slot")
        {
            State::Queued(found, snapshot) if found == self => Ok(snapshot),
            _ => Err(Error::Gone),
        }
    }

    pub(crate) fn retire(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let snapshot = self.queued(held)?;
        *held
            .access(&self.slot.state)
            .expect("original Payload slot") = State::Retiring(self, snapshot);
        Ok(())
    }

    pub(crate) fn copy_bytes(self, held: &mut TurnAccess<'_>) -> Result<Bytes, Error> {
        let snapshot = self.queued(held)?;
        let mut output = [0; super::INLINE_BYTES];
        let chosen = output.get_mut(..self.length).ok_or(Error::Capacity)?;
        snapshot.read(held, snapshot.physical, snapshot.range, chosen)?;
        Bytes::from_slice(chosen)
    }

    /// Install both preflighted roots and retain their exact branches for retirement.
    pub(crate) fn deliver(
        self,
        held: &mut TurnAccess<'_>,
        positions: [pend::PreparedPosition; 2],
    ) -> Result<(), Error> {
        let grants = self.issue_delivery_grants(held, positions)?;
        self.finish_delivery(held, grants);
        Ok(())
    }

    // Only the two actual authorizations are carried into root issuance.
    // The completed Payload state is constructed after that issuance returns,
    // not in the same large Debug frame.
    #[inline(never)]
    fn issue_delivery_grants(
        self,
        held: &mut TurnAccess<'_>,
        positions: [pend::PreparedPosition; 2],
    ) -> Result<PublishedGrants, Error> {
        let [select, read] = positions;
        let (logical, physical) = match held
            .access(&self.slot.state)
            .expect("original Payload slot")
        {
            State::Queued(found, snapshot) if *found == self => {
                (snapshot.logical, snapshot.physical)
            }
            _ => return Err(Error::Gone),
        };
        select.check::<FlatPermit>(held)?;
        read.check::<CellPermit>(held)?;
        self.slot.select.check_publications(held, 1)?;
        self.slot.read.check_publications(held, 1)?;
        let select = self
            .slot
            .select
            .issue_private_root(held, select, logical)
            .expect("preflighted Flat grant supply");
        let read = self
            .slot
            .read
            .issue_private_root(held, read, physical)
            .expect("preflighted Cell grant supply");
        Ok(PublishedGrants {
            select: Some(select),
            read: Some(read),
        })
    }

    #[inline(never)]
    fn finish_delivery(self, held: &mut TurnAccess<'_>, grants: PublishedGrants) {
        let state = held
            .access(&self.slot.state)
            .expect("original Payload slot");
        let State::Queued(found, snapshot) = *state else {
            unreachable!("preflighted Payload");
        };
        assert!(found == self);
        *state = State::Delivered(self, snapshot, grants);
    }

    pub(crate) fn plan_read(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.plan(plan);
        self.discover()?.plan_read(plan);
        Ok(())
    }

    pub(crate) fn select(
        self,
        held: &mut TurnAccess<'_>,
        permit: FlatPermit,
        offset: usize,
        length: usize,
    ) -> Result<crate::basis::flat::HeldAt, Error> {
        let range = self.window(offset, length)?;
        let original = self.live(held)?;
        Ok(original.check_select(permit, range)?)
    }

    pub(crate) fn read(
        self,
        held: &mut TurnAccess<'_>,
        permit: CellPermit,
        offset: usize,
        output: &mut [u8],
    ) -> Result<(), Error> {
        if output.len() > super::INLINE_BYTES {
            return Err(Error::Scope);
        }
        let range = self.window(offset, output.len())?;
        self.live(held)?.read(held, permit, range, output)?;
        Ok(())
    }

    fn window(self, offset: usize, length: usize) -> Result<ByteRange, Error> {
        let end = offset.checked_add(length).ok_or(Error::Scope)?;
        if end > self.length {
            return Err(Error::Scope);
        }
        ByteRange::new(ByteOffset::new(offset as u64), ByteOffset::new(end as u64))
            .ok_or(Error::Scope)
    }

    fn live(self, held: &mut TurnAccess<'_>) -> Result<Snapshot, Error> {
        let state = *held
            .access(&self.slot.state)
            .expect("original Payload slot");
        match state {
            State::Delivered(found, original, _) if found == self => Ok(original),
            _ => Err(Error::Gone),
        }
    }

    // Settle one exact grant before the original physical retirement.
    // Actual Record return belongs to its typed Pool and may run later.
    #[inline(never)]
    fn advance_grants(self, mode: TurnMode) -> Result<Option<Snapshot>, Error> {
        let original = self.slot.state.acquire(|state| match *state {
            State::Delivered(found, _, grants) if found == self => {
                Ok(grants.select.or(grants.read))
            }
            State::Retiring(found, _) if found == self => Ok(None),
            _ => Err(Error::Gone),
        })??;
        let mut work = TurnWorkspace::<3>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        let pending = match original {
            Some(branch) => match branch.plan_root_retirement(&mut plan) {
                Ok(()) => true,
                // The exact old private root can already have been returned
                // by its independent supplier, never by a new publication.
                Err(pend::Error::Receiver) => false,
                Err(error) => return Err(error.into()),
            },
            None => false,
        };
        plan.acquire(mode, |held| {
            let state = *held
                .access(&self.slot.state)
                .expect("original Payload slot");
            match state {
                State::Delivered(found, snapshot, mut grants) if found == self => {
                    if grants.select.or(grants.read) != original {
                        return Ok(None);
                    }
                    let branch = original.ok_or(Error::Conflict)?;
                    if pending {
                        match branch.detach_empty_root(held) {
                            Ok(()) => {}
                            Err(pend::Error::References | pend::Error::Installed) => {
                                return Ok(None);
                            }
                            Err(error) => return Err(error.into()),
                        }
                    }
                    let next = if grants.select.is_some() {
                        grants.select = None;
                        State::Delivered(self, snapshot, grants)
                    } else {
                        State::Retiring(self, snapshot)
                    };
                    *held
                        .access(&self.slot.state)
                        .expect("original Payload slot") = next;
                    Ok(None)
                }
                State::Retiring(found, snapshot) if found == self => Ok(Some(snapshot)),
                _ => Err(Error::Gone),
            }
        })?
    }
}

impl From<crate::basis::cell::Error> for Error {
    fn from(error: crate::basis::cell::Error) -> Self {
        Self::Cell(error)
    }
}

impl From<crate::basis::flat::Error> for Error {
    fn from(error: crate::basis::flat::Error) -> Self {
        Self::Flat(error)
    }
}
