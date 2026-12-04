//! Joint delivery between the original FIFO and the exact receiving Cage.

mod pull;

/// A FIFO whose outstanding Pull retains its exact Cage destination.
pub type Queue<const N: usize> = copy::Queue<N, crate::basis::cage::CopyDelivery>;

use super::cage::SourceError;
use crate::{
    basis::{cage, copy, pend},
    metal::sync::treaty::TurnAcquireError,
};

#[cfg(limen_target)]
use super::{HoldingSource, cage::CageSource, holding::CAGE_HOLDING_TURNS};
#[cfg(limen_target)]
use crate::{
    basis::{
        cage::PayloadResult,
        cell::CellPermit,
        flat::{FlatPermit, HeldAt},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Copy(copy::Error),
    Cage(cage::Error),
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
#[cfg(limen_target)]
pub fn select_payload(
    recipient: CageSource<'_>,
    result: PayloadResult,
    offset: usize,
    length: usize,
    mode: TurnMode,
) -> Result<HeldAt, Error> {
    let select = HoldingSource::<FlatPermit>::from((recipient, result.select)).discover()?;
    let mut work = TurnWorkspace::<{ 1 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = work.plan();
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
#[cfg(limen_target)]
pub fn read_payload(
    recipient: CageSource<'_>,
    result: PayloadResult,
    offset: usize,
    output: &mut [u8],
    mode: TurnMode,
) -> Result<(), Error> {
    let read = HoldingSource::<CellPermit>::from((recipient, result.read)).discover()?;
    let mut work = TurnWorkspace::<{ 3 + CAGE_HOLDING_TURNS }>::new();
    let mut plan = work.plan();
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
