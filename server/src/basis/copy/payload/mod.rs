//! Independent physical custody for one queued or delivered Cell payload.

use core::ptr;

mod authority;
mod delivery;
mod retirement;
pub(in crate::basis) use delivery::PrivateSeal;

use crate::basis::copy::Publication;
use crate::{
    basis::{
        cell::{CellPermit, CellStorage, InitializedCell},
        flat::{
            FlatPermit, FlatRetirement, FlatStorage,
            snapshot::{Placement, Snapshot},
        },
        pend::{PendLocator, PendPool, initial::Handle},
    },
    utils::{
        allocator::treaty::MappedStorage,
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use crate::basis::copy::{
    Error, MessageId, Payload, Permit, Queue, ReservationId, Rights, message::Message,
};
use crate::basis::pend::{HOLDING_TURNS, HoldingAccess};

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
        flat: &'static FlatStorage,
        cell: &'static CellStorage,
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
}

impl<const N: usize> Queue<N> {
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
            self.plan(&mut plan);
            plan.insert(&target.state).expect("original Payload slot");
            producer.plan(&mut plan)?;
            target.placement.plan(&mut plan, source)?;
            plan.acquire(mode, |held| {
                producer.resolve(held)?.check(key.scope(), Rights::PUSH)?;
                let state = self.locked(held, key.scope())?;
                state.open()?;
                state.check_reserved(
                    key,
                    crate::basis::copy::Producer::trusted(producer),
                    input.len(),
                )?;
                let message = MessageId(key);
                let reference = target.install(held, source, message, &mut pending, input.len())?;
                self.locked(held, key.scope())
                    .expect("protected queue")
                    .publish_reserved(key, Payload::Snapshot(reference));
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
            match *state.entry(original)? {
                Message::Published(Publication {
                    payload: Payload::Inline(bytes),
                    ..
                }) => Ok(bytes),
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
            self.plan(&mut plan);
            plan.insert(&target.state).expect("original Payload slot");
            consumer.plan(&mut plan)?;
            target.placement.plan(&mut plan, source)?;
            plan.acquire(mode, |held| {
                consumer.resolve(held)?.check(original.scope(), Rights::PULL)?;
                let state = self.locked(held, original.scope())?;
                state.open()?;
                if state.front(original.scope()) != Some(original)
                    || !matches!(*state.entry(original)?, Message::Published(Publication { payload: Payload::Inline(found), .. }) if found == bytes)
                {
                    return Err(Error::Conflict);
                }
                let payload = target.install(held, source, message, &mut pending, bytes.as_slice().len())?;
                self.locked(held, original.scope()).expect("protected queue")
                    .promote(original, Payload::Snapshot(payload));
                Ok(())
            })?
        })();
        result.map_err(|error| (pending.expect("unpublished storage").into_material(), error))
    }
}

impl PayloadRef {
    pub(in crate::basis) fn message(self) -> MessageId {
        self.message
    }

    pub(in crate::basis) fn length(self) -> usize {
        self.length
    }

    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.slot.state)
            .expect("original Payload slot");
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
