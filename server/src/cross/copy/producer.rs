//! Bind inline production to the actual calling Unit and installed Cage slot.

use super::{Error, Queue};
use crate::{
    basis::{
        cage::LocalHandle,
        copy::{Bytes, MessageId, Permit, Producer, QueueId, ReservationId},
        pend,
    },
    cross::{
        HoldingSource,
        cage::SourceError,
        execution::Current,
        holding::{Admission, CAGE_HOLDING_TURNS},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

fn capture(
    current: &Current,
    handle: LocalHandle,
) -> Result<(Admission<Permit>, Producer), Error> {
    let cage = current.cage_source()?.ok_or(SourceError::Protection)?;
    let source = HoldingSource::from((cage, handle)).discover()?;
    let (units, unit) = current.source_unit();
    let unit = units.locator(unit).map_err(SourceError::from)?;
    let producer = Producer::bound(source.candidate(), unit);
    Ok((source, producer))
}

impl<const N: usize> Queue<N> {
    /// The original Unit owns this reservation until publication or recovery.
    /// No physical payload or borrowed queue bytes escape this operation.
    pub fn reserve_inline_from(
        &self,
        current: &Current,
        handle: LocalHandle,
        id: QueueId,
        length: usize,
        mode: TurnMode,
    ) -> Result<ReservationId, Error> {
        let (source, producer) = capture(current, handle)?;
        let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            source.holding(held)?;
            Ok(self.reserve_bound(held, id, producer, length)?)
        })?
    }

    /// The candidate bytes are a bounded private value, not a reference
    /// into the FIFO. Ending or reusing the original Unit rejects publication.
    pub fn publish_inline_from(
        &self,
        current: &Current,
        handle: LocalHandle,
        reservation: ReservationId,
        input: &[u8],
        mode: TurnMode,
    ) -> Result<MessageId, Error> {
        let bytes = Bytes::from_slice(input)?;
        let (source, producer) = capture(current, handle)?;
        let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            source.holding(held)?;
            Ok(self.publish_bound(held, reservation, producer, bytes)?)
        })?
    }

    /// An abandoned bound reservation also remains discoverable by the
    /// queue's independent producer retirement cursor.
    pub fn cancel_inline_from(
        &self,
        current: &Current,
        handle: LocalHandle,
        reservation: ReservationId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let (source, producer) = capture(current, handle)?;
        let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
        let mut pins = [const { None }; pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        self.plan(&mut plan);
        source.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            source.holding(held)?;
            Ok(self.cancel_bound(held, reservation, producer)?)
        })?
    }
}
