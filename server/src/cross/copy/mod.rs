//! Joint delivery between the original FIFO and the exact receiving Cage.

mod producer;
mod pull;
mod recovery;
pub use recovery::ServiceProgress;

/// A FIFO whose outstanding Pull retains its exact Cage destination.
pub use crate::basis::copy::Queue;

use super::{
    HoldingSource,
    holding::CAGE_HOLDING_TURNS,
    holding::{CageSource, SourceError},
};
use crate::{
    basis::{
        cage::{self, PayloadResult},
        cell::CellPermit,
        copy,
        flat::{FlatPermit, HeldAt},
        pend,
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Copy(copy::Error),
    Cage(cage::Error),
    Continuation(crate::cross::continuation::Error),
}

impl From<crate::cross::continuation::Error> for Error {
    fn from(error: crate::cross::continuation::Error) -> Self {
        Self::Continuation(error)
    }
}

impl From<SourceError> for Error {
    fn from(error: SourceError) -> Self {
        Self::Source(error)
    }
}

impl From<TurnAcquireError> for Error {
    fn from(error: TurnAcquireError) -> Self {
        Self::Acquire(error)
    }
}

impl From<copy::Error> for Error {
    fn from(error: copy::Error) -> Self {
        Self::Copy(error)
    }
}

impl From<cage::Error> for Error {
    fn from(error: cage::Error) -> Self {
        Self::Cage(error)
    }
}
impl From<pend::Error> for Error {
    fn from(error: pend::Error) -> Self {
        Self::Copy(error.into())
    }
}

/// Select the exact Flat placement with the independently installed SELECT.
pub fn select_payload(
    recipient: CageSource<'_>,
    result: PayloadResult,
    offset: usize,
    length: usize,
    mode: TurnMode,
) -> Result<HeldAt, Error> {
    let select = HoldingSource::<FlatPermit>::from((recipient, result.select)).discover()?;
    let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
    let mut pins = [const { None }; pend::HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    select.plan(&mut plan)?;
    result.original.plan(&mut plan);
    plan.acquire(mode, |held| {
        let permit = select
            .holding(held)?
            .resolve(held)
            .map_err(SourceError::from)?;
        Ok(result.original.select(held, permit, offset, length)?)
    })?
}

/// Read a bounded chunk with the independently installed Cell READ.
pub fn read_payload(
    recipient: CageSource<'_>,
    result: PayloadResult,
    offset: usize,
    output: &mut [u8],
    mode: TurnMode,
) -> Result<(), Error> {
    let read = HoldingSource::<CellPermit>::from((recipient, result.read)).discover()?;
    let mut work = TurnWorkspace::<{ 3 + CAGE_HOLDING_TURNS }>::new();
    let mut pins = [const { None }; pend::HOLDING_PINS];
    let mut plan = work.plan_with_pins(&mut pins);
    read.plan(&mut plan)?;
    result.original.plan_read(&mut plan)?;
    plan.acquire(mode, |held| {
        let physical = read
            .holding(held)?
            .resolve(held)
            .map_err(SourceError::from)?;
        Ok(result.original.read(held, physical, offset, output)?)
    })?
}
