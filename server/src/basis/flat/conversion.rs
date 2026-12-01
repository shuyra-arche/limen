//! Original logical and physical dispositions convert in one protected commit.

use core::{array, ptr};

use limen_treaty::model::{PageOffset, PageRange, PhysicalAddress};

use super::MaintenanceRequestId;
use super::{
    Error, Flat, FlatPermit, FlatRight, HeldAt, HoldingAccess, HoldingLocator, HoldingObservation,
    TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace, maintenance::control,
};
use crate::basis::cell::{AccessId, CellSlot, MaintenanceId, conversion};
use crate::basis::pend::HOLDING_TURNS;
use crate::metal::memory::allocator::treaty::{ConversionInput, MAX_CONVERSION_PARTS};

#[cfg(test)]
#[path = "../../../tests/basis/flat/conversion.rs"]
pub(super) mod tests;

fn replay_attempt<T>(
    mut replay: impl FnMut() -> Result<Option<T>, Error>,
    attempt: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    if let Some(result) = replay()? {
        return Ok(result);
    }
    match attempt() {
        Ok(result) => Ok(result),
        Err(error) => replay().ok().flatten().ok_or(error),
    }
}

/// The original maintained Holding and its live controller for conversion.
#[derive(Clone, Copy)]
pub struct ConversionSource {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub request: MaintenanceRequestId,
    pub control: HoldingAccess<FlatPermit>,
}

impl ConversionSource {
    fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.request.plan(plan);
        Ok(self.control.plan(plan)?)
    }

    fn physical(self) -> conversion::ConversionSource {
        conversion::ConversionSource {
            round: self.round,
            after: self.after,
            control: control::ordinary(self.control.reference()).physical(),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Boundary {
    held: HeldAt,
    round: MaintenanceId,
    after: Option<AccessId>,
    request: MaintenanceRequestId,
    control: HoldingLocator<FlatPermit>,
}

impl From<ConversionSource> for Boundary {
    fn from(source: ConversionSource) -> Self {
        Self {
            held: source.held,
            round: source.round,
            after: source.after,
            request: source.request,
            control: source.control.reference(),
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Operation<const N: usize> {
    Split {
        source: Boundary,
        cuts: [Option<PageOffset>; N],
        slots: [usize; N],
        authority: HoldingLocator<FlatPermit>,
    },
    Merge {
        sources: [Boundary; N],
        slot: usize,
        authority: HoldingLocator<FlatPermit>,
    },
}

impl<const N: usize> Operation<N> {
    fn split(
        source: ConversionSource,
        cuts: &[PageOffset],
        outputs: [&'static CellSlot; N],
        authority: HoldingAccess<FlatPermit>,
    ) -> Self {
        Self::Split {
            source: source.into(),
            cuts: array::from_fn(|index| cuts.get(index).copied()),
            slots: outputs.map(|slot| ptr::from_ref(slot).addr()),
            authority: authority.reference(),
        }
    }

    fn merge(
        sources: [ConversionSource; N],
        output: &'static CellSlot,
        authority: HoldingAccess<FlatPermit>,
    ) -> Self {
        Self::Merge {
            sources: sources.map(Boundary::from),
            slot: ptr::from_ref(output).addr(),
            authority: authority.reference(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversionReceipt<const N: usize = 2> {
    Split {
        original: HeldAt,
        outputs: [HoldingObservation; N],
    },
    Merge {
        originals: [HeldAt; N],
        output: HoldingObservation,
    },
}

#[derive(Clone, Copy)]
struct Completed<const N: usize> {
    operation: Operation<N>,
    receipt: ConversionReceipt<N>,
}

/// A prepaid result position. The original outcome survives removal of
/// every input and later reuse of the logical or physical coordinates.
pub struct FlatConversion<const N: usize = 2>(TurnLock<Option<Completed<N>>>);

impl<const N: usize> FlatConversion<N> {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn observe(&self) -> Result<Option<ConversionReceipt<N>>, Error> {
        Ok(self
            .0
            .acquire(|result| result.map(|result| result.receipt))?)
    }

    pub fn acknowledge(&self, original: ConversionReceipt<N>) -> Result<(), Error> {
        self.0.acquire(|result| {
            if result.is_none_or(|completed| completed.receipt != original) {
                return Err(Error::Scope);
            }
            *result = None;
            Ok(())
        })?
    }

    fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original conversion result");
    }

    fn original(
        completed: Option<Completed<N>>,
        operation: Operation<N>,
    ) -> Result<Option<ConversionReceipt<N>>, Error> {
        match completed {
            None => Ok(None),
            Some(done) if done.operation == operation => Ok(Some(done.receipt)),
            Some(_) => Err(Error::Conflict),
        }
    }

    fn replay(&self, operation: Operation<N>) -> Result<Option<ConversionReceipt<N>>, Error> {
        self.0
            .acquire(|completed| Self::original(*completed, operation))?
    }

    fn check(
        &self,
        held: &mut TurnAccess<'_>,
        operation: Operation<N>,
    ) -> Result<Option<ConversionReceipt<N>>, Error> {
        Self::original(
            *held.access(&self.0).expect("original conversion result"),
            operation,
        )
    }

    fn finish(
        &self,
        held: &mut TurnAccess<'_>,
        operation: Operation<N>,
        receipt: ConversionReceipt<N>,
    ) {
        let result = held.access(&self.0).expect("original conversion result");
        assert!(result.is_none());
        *result = Some(Completed { operation, receipt });
    }
}

impl<const N: usize> Default for FlatConversion<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    /// Split one complete quiescent Holding at an interior logical page.
    /// The original bytes and accounting remain assigned to the outputs.
    pub fn split(
        &self,
        source: ConversionSource,
        cut: PageOffset,
        outputs: [&'static CellSlot; 2],
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion,
        mode: TurnMode,
    ) -> Result<ConversionReceipt, Error> {
        self.split_many(source, &[cut], outputs, authority, receipt, mode)
    }

    /// Replace one Holding with a bounded set of disjoint ordered outputs.
    /// All cuts, cells and source accounting are covered by one commit.
    pub fn split_many<const N: usize>(
        &self,
        source: ConversionSource,
        cuts: &[PageOffset],
        outputs: [&'static CellSlot; N],
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion<N>,
        mode: TurnMode,
    ) -> Result<ConversionReceipt<N>, Error> {
        if !(2..=MAX_CONVERSION_PARTS).contains(&N) || cuts.len() != N - 1 {
            return Err(Error::Capacity);
        }
        if source.held.flat != self.id {
            return Err(Error::Scope);
        }
        let operation = Operation::split(source, cuts, outputs, authority);
        replay_attempt(
            || receipt.replay(operation),
            || {
                let original_plan = self.prepare_holding(source.held)?;
                let cell = original_plan.reference();
                let extent = self.range(source.held.start, cell)?;
                let mut ranges = [extent; N];
                let mut physical_cuts = [PhysicalAddress::new(0); N];
                let mut start = extent.start();
                for (index, &cut) in cuts.iter().enumerate() {
                    if cut >= extent.end() {
                        return Err(Error::Scope);
                    }
                    ranges[index] = PageRange::new(start, cut).ok_or(Error::Scope)?;
                    let bytes = (cut.get() - extent.start().get())
                        .checked_mul(self.granule.get())
                        .ok_or(Error::Scope)?;
                    physical_cuts[index] = PhysicalAddress::new(
                        cell.physical()
                            .start()
                            .get()
                            .checked_add(bytes)
                            .ok_or(Error::Scope)?,
                    );
                    start = cut;
                }
                ranges[N - 1] = PageRange::new(start, extent.end()).expect("last cut within scope");
                let allocator = cell
                    .conversion_input()?
                    .plan_split_many::<N>(&physical_cuts[..N - 1])?;
                let physical = allocator.outputs();

                // Flat, input Cell and request, conversion receipt, Region, Allowance,
                // the output Cells, and two separately installed grants.
                let mut workspace =
                    TurnWorkspace::<{ MAX_CONVERSION_PARTS + 6 + 2 * HOLDING_TURNS }>::new();
                let mut plan = workspace.plan();
                original_plan.plan(&mut plan);
                source.plan(&mut plan)?;
                for output in outputs {
                    output.plan(&mut plan);
                }
                authority.plan(&mut plan)?;
                receipt.plan(&mut plan);
                allocator.plan(&mut plan)?;
                plan.acquire(mode, |held| {
                    if let Some(done) = receipt.check(held, operation)? {
                        return Ok(done);
                    }
                    let state = self.locked(held)?;
                    state.check_ordinary()?;
                    state.check_open()?;
                    self.check_right(held, source.held, authority.reference(), FlatRight::Split)?;
                    self.check_right(
                        held,
                        source.held,
                        source.control.reference(),
                        FlatRight::Maintain,
                    )?;
                    original_plan.cell(held)?;
                    let state = self.locked(held)?;
                    state.holdings.check_replacement([source.held], ranges)?;
                    let active = self.check_exit(
                        held,
                        source.held,
                        cell,
                        source.round,
                        source.after,
                        source.request,
                        Some(control::ordinary(source.control.reference())),
                    )?;
                    let physical_source = source.physical();
                    let inputs =
                        conversion::check_split_many(held, (cell, physical_source), physical)?;
                    let output_slots = conversion::check_outputs(held, outputs)?;
                    let ready = allocator.preflight(held, inputs)?;

                    self.finish_request(
                        held,
                        source.held,
                        source.request,
                        active,
                        source.after,
                        super::MaintenanceResult::Converted,
                    );
                    let original = self
                        .locked(held)
                        .expect("original Flat")
                        .remove(source.held);
                    // All source, Cell, Flat, and resident result checks precede the
                    // first write, and the output slots stay in this same Turn.
                    let (retired, mappings) = unsafe {
                        conversion::split_material_many(held, (original, physical_source), physical)
                    };
                    let allocations = unsafe { ready.commit(held, retired) };
                    let mut outputs = output_slots
                        .into_iter()
                        .zip(allocations)
                        .zip(mappings)
                        .zip(ranges);
                    let outputs = array::from_fn(|_| {
                        let (((slot, allocation), mapping), range) =
                            outputs.next().expect("preflighted output");
                        let cell = slot.publish(held, allocation, mapping);
                        self.locked(held)
                            .expect("original Flat")
                            .holdings
                            .publish_replacement(range, cell)
                    });
                    let result = ConversionReceipt::Split {
                        original: source.held,
                        outputs,
                    };
                    receipt.finish(held, operation, result);
                    Ok(result)
                })?
            },
        )
    }

    /// Merge two consecutive quiescent sibling ranges.
    pub fn merge(
        &self,
        sources: [ConversionSource; 2],
        output: &'static CellSlot,
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion,
        mode: TurnMode,
    ) -> Result<ConversionReceipt, Error> {
        self.merge_many(sources, output, authority, receipt, mode)
    }

    /// Merge a bounded consecutive sequence with one shared retained
    /// mapping origin. All but the last input must fill their pages.
    pub fn merge_many<const N: usize>(
        &self,
        sources: [ConversionSource; N],
        output: &'static CellSlot,
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion<N>,
        mode: TurnMode,
    ) -> Result<ConversionReceipt<N>, Error> {
        if !(2..=MAX_CONVERSION_PARTS).contains(&N) {
            return Err(Error::Capacity);
        }
        if sources.iter().any(|source| source.held.flat != self.id) {
            return Err(Error::Scope);
        }
        let operation = Operation::merge(sources, output, authority);
        replay_attempt(
            || receipt.replay(operation),
            || {
                let mut originals = [None; N];
                let mut allocations = [None; N];
                for (index, source) in sources.iter().enumerate() {
                    let original = self.prepare_holding(source.held)?;
                    allocations[index] = Some(original.reference().conversion_input()?);
                    originals[index] = Some(original);
                }
                let originals = originals.map(|original| original.expect("original Holding"));
                let cells = originals.map(|original| original.reference());
                let allocator = ConversionInput::plan_merge_many(
                    allocations.map(|item| item.expect("original Allocation")),
                )?;
                let [physical] = allocator.outputs();

                // Flat, output Cell, conversion receipt, Region, Allowance, and the
                // disposition grant; each input adds a Cell, request, and grant.
                let mut workspace = TurnWorkspace::<
                    { 5 + HOLDING_TURNS + (2 + HOLDING_TURNS) * MAX_CONVERSION_PARTS },
                >::new();
                let mut plan = workspace.plan();
                for (original, source) in originals.into_iter().zip(sources) {
                    original.plan(&mut plan);
                    source.plan(&mut plan)?;
                }
                output.plan(&mut plan);
                authority.plan(&mut plan)?;
                receipt.plan(&mut plan);
                allocator.plan(&mut plan)?;
                plan.acquire(mode, |held| {
                    if let Some(done) = receipt.check(held, operation)? {
                        return Ok(done);
                    }
                    let state = self.locked(held)?;
                    state.check_ordinary()?;
                    state.check_open()?;
                    for source in sources {
                        self.check_right(
                            held,
                            source.held,
                            authority.reference(),
                            FlatRight::Merge,
                        )?;
                        self.check_right(
                            held,
                            source.held,
                            source.control.reference(),
                            FlatRight::Maintain,
                        )?;
                    }
                    for original in originals {
                        original.cell(held)?;
                    }
                    let state = self.locked(held)?;
                    let start = sources[0].held.start;
                    let mut end = start;
                    for (index, (source, cell)) in sources.into_iter().zip(cells).enumerate() {
                        let original = state.original(source.held)?;
                        if original.range.start() != end {
                            return Err(Error::Scope);
                        }
                        end = original.range.end();
                        if index != N - 1
                            && (end.get() - original.range.start().get())
                                .checked_mul(self.granule.get())
                                != Some(cell.physical().length().get())
                        {
                            return Err(Error::Scope);
                        }
                    }
                    let range = PageRange::new(start, end).expect("ordered inputs");
                    state
                        .holdings
                        .check_replacement(sources.map(|source| source.held), [range])?;
                    let mut active = [None; N];
                    for (index, source) in sources.iter().enumerate() {
                        active[index] = Some(self.check_exit(
                            held,
                            source.held,
                            cells[index],
                            source.round,
                            source.after,
                            source.request,
                            Some(control::ordinary(source.control.reference())),
                        )?);
                    }
                    let witnesses: [_; N] =
                        array::from_fn(|index| (cells[index], sources[index].physical()));
                    let inputs = conversion::check_merge_many(held, witnesses, physical)?;
                    let [slot] = conversion::check_outputs(held, [output])?;
                    let ready = allocator.preflight(held, inputs)?;

                    for (source, active) in sources.iter().zip(active) {
                        self.finish_request(
                            held,
                            source.held,
                            source.request,
                            active.expect("preflighted exit"),
                            source.after,
                            super::MaintenanceResult::Converted,
                        );
                    }
                    let state = self.locked(held).expect("original Flat");
                    let originals =
                        sources.map(|source| (state.remove(source.held), source.physical()));
                    // The exact sources and output owner are preflighted and protected.
                    let (retired, [mapping]) =
                        unsafe { conversion::merge_material_many(held, originals) };
                    let [allocation] = unsafe { ready.commit(held, retired) };
                    let cell = slot.publish(held, allocation, mapping);
                    let output = self
                        .locked(held)
                        .expect("original Flat")
                        .holdings
                        .publish_replacement(range, cell);
                    let result = ConversionReceipt::Merge {
                        originals: sources.map(|source| source.held),
                        output,
                    };
                    receipt.finish(held, operation, result);
                    Ok(result)
                })?
            },
        )
    }
}
