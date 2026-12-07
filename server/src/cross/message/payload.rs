//! Read the exact paired payload grants left by the original delivery.
use super::Error;
use crate::{
    basis::{
        cage::PayloadResult,
        cell::CellPermit,
        flat::{FlatPermit, HeldAt},
        pend,
    },
    cross::{
        holding::HoldingSource,
        holding::{CAGE_HOLDING_TURNS, CageSource, SourceError},
    },
    metal::sync::treaty::{TurnMode, TurnWorkspace},
};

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
