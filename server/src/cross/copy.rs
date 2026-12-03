//! Live selection and reads through the original Cage holdings of a Copy payload.

use crate::{
    basis::{
        cage::PayloadResult,
        cell::CellPermit,
        copy,
        flat::{FlatPermit, HeldAt},
    },
    metal::sync::treaty::{TurnAcquireError, TurnMode, TurnWorkspace},
};

use super::{
    HoldingSource,
    cage::{CageSource, SourceError},
    holding::CAGE_HOLDING_TURNS,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Acquire(TurnAcquireError),
    Source(SourceError),
    Copy(copy::Error),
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
