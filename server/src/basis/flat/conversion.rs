//! Original logical and physical dispositions convert in one protected commit.

use core::{array, ptr};

use limen_treaty::model::{ByteLength, PageOffset, PageRange, PhysicalAddress};

use super::{
    Error, Flat, FlatPermit, FlatRight, HeldAt, HoldingInfo, Phase, RootHolding, RootRef, State,
    TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace, reserve_error,
};
use crate::basis::cell::{
    AccessId, Cell, CellSlot, ConversionSource, MaintenanceId, MaintenanceRequestId, conversion,
};
use crate::metal::identity::treaty::Generation;

#[derive(Clone, Copy, Eq, PartialEq)]
struct Boundary {
    held: HeldAt,
    round: MaintenanceId,
    after: Option<AccessId>,
    request: MaintenanceRequestId,
    control: RootRef<FlatPermit>,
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
enum Operation {
    Split {
        source: Boundary,
        cut: PageOffset,
        slots: [usize; 2],
        authority: RootRef<FlatPermit>,
    },
    Merge {
        sources: [Boundary; 2],
        slot: usize,
        authority: RootRef<FlatPermit>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversionReceipt {
    Split {
        original: HeldAt,
        outputs: [HoldingInfo; 2],
    },
    Merge {
        originals: [HeldAt; 2],
        output: HoldingInfo,
    },
}

#[derive(Clone, Copy)]
struct Completed {
    operation: Operation,
    receipt: ConversionReceipt,
}

/// A prepaid result position. The original outcome survives removal of
/// every input and later reuse of the logical or physical coordinates.
pub struct FlatConversion(TurnLock<Option<Completed>>);

impl FlatConversion {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn observe(&self) -> Result<Option<ConversionReceipt>, Error> {
        Ok(self
            .0
            .acquire(|result| result.map(|result| result.receipt))?)
    }

    pub fn acknowledge(&self, original: ConversionReceipt) -> Result<(), Error> {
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
        completed: Option<Completed>,
        operation: Operation,
    ) -> Result<Option<ConversionReceipt>, Error> {
        match completed {
            None => Ok(None),
            Some(done) if done.operation == operation => Ok(Some(done.receipt)),
            Some(_) => Err(Error::Conflict),
        }
    }

    fn replay(&self, operation: Operation) -> Result<Option<ConversionReceipt>, Error> {
        self.0
            .acquire(|completed| Self::original(*completed, operation))?
    }

    fn check(
        &self,
        held: &mut TurnAccess<'_>,
        operation: Operation,
    ) -> Result<Option<ConversionReceipt>, Error> {
        Self::original(
            *held.access(&self.0).expect("original conversion result"),
            operation,
        )
    }

    fn finish(&self, held: &mut TurnAccess<'_>, operation: Operation, receipt: ConversionReceipt) {
        let result = held.access(&self.0).expect("original conversion result");
        assert!(result.is_none());
        *result = Some(Completed { operation, receipt });
    }
}

impl Default for FlatConversion {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    fn check_replacement<const INPUTS: usize, const OUTPUTS: usize>(&self) -> Result<(), Error> {
        self.check_open()?;
        let mut last = self.last_holding;
        for _ in 0..OUTPUTS {
            last = Some(Generation::next(last).ok_or(Error::Exhausted)?);
        }
        // Any input slot becomes usable: its issuance count can be no
        // greater than this Flat's checked whole-instance consumption.
        self.entries
            .check_reserve(OUTPUTS.saturating_sub(INPUTS))
            .map_err(reserve_error)
    }

    fn publish_converted(&mut self, range: PageRange, cell: Cell) -> HoldingInfo {
        let insertion = self
            .prepare(range)
            .expect("preflighted replacement coverage");
        let id = cell.id();
        let physical = cell.physical();
        HoldingInfo {
            held: self.publish(insertion, range, cell),
            range,
            cell: id,
            physical,
        }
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
        authority: RootHolding<FlatPermit>,
        receipt: &'static FlatConversion,
        mode: TurnMode,
    ) -> Result<ConversionReceipt, Error> {
        if source.held.flat != self.id {
            return Err(Error::Scope);
        }
        let operation = Operation::Split {
            source: source.into(),
            cut,
            slots: outputs.map(|slot| ptr::from_ref(slot).addr()),
            authority: authority.reference(),
        };
        if let Some(done) = receipt.replay(operation)? {
            return Ok(done);
        }

        let cell = self.reference(source.held)?;
        let bytes = cut
            .get()
            .checked_sub(source.held.start.get())
            .and_then(|pages| pages.checked_mul(self.granule.get()))
            .ok_or(Error::Scope)?;
        let offset = ByteLength::new(bytes);
        let physical_cut = PhysicalAddress::new(
            cell.physical()
                .start()
                .get()
                .checked_add(bytes)
                .ok_or(Error::Scope)?,
        );
        let allocator = cell.conversion_input()?.plan_split(physical_cut)?;
        let physical = allocator.outputs();

        let mut workspace = TurnWorkspace::<10>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        cell.slot().plan(&mut plan);
        source.plan(&mut plan);
        for output in outputs {
            output.plan(&mut plan);
        }
        authority.plan(&mut plan);
        receipt.plan(&mut plan);
        allocator.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            if let Some(done) = receipt.check(held, operation)? {
                return Ok(done);
            }
            self.check_right(
                held,
                source.held,
                authority.reference(),
                FlatRight::Split,
                true,
            )?;
            let state = self.locked(held)?;
            let original = state.original(source.held)?;
            if original.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            let ranges = [
                PageRange::new(original.range.start(), cut).ok_or(Error::Scope)?,
                PageRange::new(cut, original.range.end()).ok_or(Error::Scope)?,
            ];
            state.check_replacement::<1, 2>()?;
            let inputs = conversion::check_split(held, (cell, source), offset, physical)?;
            let output_slots = conversion::check_outputs(held, outputs)?;
            let ready = allocator.preflight(held, inputs)?;

            let original = self
                .locked(held)
                .expect("original Flat")
                .remove(source.held);
            // All source, Cell, Flat, and resident result checks precede the
            // first write, and the output slots stay in this same Turn.
            let (retired, mappings) =
                unsafe { conversion::split_material(held, (original, source), offset) };
            let allocations = unsafe { ready.commit(held, retired) };
            let mut allocations = allocations.into_iter();
            let mut mappings = mappings.into_iter();
            let mut slots = output_slots.into_iter();
            let mut ranges = ranges.into_iter();
            let outputs = array::from_fn(|_| {
                let cell = slots.next().unwrap().publish(
                    held,
                    allocations.next().unwrap(),
                    mappings.next().unwrap(),
                );
                self.locked(held)
                    .expect("original Flat")
                    .publish_converted(ranges.next().unwrap(), cell)
            });
            let result = ConversionReceipt::Split {
                original: source.held,
                outputs,
            };
            receipt.finish(held, operation, result);
            Ok(result)
        })?
    }

    /// Merge exactly two consecutive quiescent sibling ranges. Physical
    /// adjacency alone cannot establish a single live mapping provenance.
    pub fn merge(
        &self,
        sources: [ConversionSource; 2],
        output: &'static CellSlot,
        authority: RootHolding<FlatPermit>,
        receipt: &'static FlatConversion,
        mode: TurnMode,
    ) -> Result<ConversionReceipt, Error> {
        if sources.iter().any(|source| source.held.flat != self.id) {
            return Err(Error::Scope);
        }
        let operation = Operation::Merge {
            sources: sources.map(Boundary::from),
            slot: ptr::from_ref(output).addr(),
            authority: authority.reference(),
        };
        if let Some(done) = receipt.replay(operation)? {
            return Ok(done);
        }
        let [left, right] = sources;
        let cells = [self.reference(left.held)?, self.reference(right.held)?];
        if cells[0].id() == cells[1].id() {
            return Err(Error::Scope);
        }
        let allocator = cells[0]
            .conversion_input()?
            .plan_merge(cells[1].conversion_input()?)?;
        let [physical] = allocator.outputs();

        let mut workspace = TurnWorkspace::<12>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat");
        for (cell, source) in cells.into_iter().zip(sources) {
            cell.slot().plan(&mut plan);
            source.plan(&mut plan);
        }
        output.plan(&mut plan);
        authority.plan(&mut plan);
        receipt.plan(&mut plan);
        allocator.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            if let Some(done) = receipt.check(held, operation)? {
                return Ok(done);
            }
            for source in sources {
                self.check_right(
                    held,
                    source.held,
                    authority.reference(),
                    FlatRight::Merge,
                    true,
                )?;
            }
            let state = self.locked(held)?;
            let a = state.original(left.held)?;
            let b = state.original(right.held)?;
            if a.cell.id() != cells[0].id()
                || b.cell.id() != cells[1].id()
                || a.range.end() != b.range.start()
                || (a.range.end().get() - a.range.start().get()).checked_mul(self.granule.get())
                    != Some(a.cell.physical().length().get())
            {
                return Err(Error::Scope);
            }
            let range = PageRange::new(a.range.start(), b.range.end()).expect("ordered inputs");
            state.check_replacement::<2, 1>()?;
            let inputs =
                conversion::check_merge(held, [(cells[0], left), (cells[1], right)], physical)?;
            let [slot] = conversion::check_outputs(held, [output])?;
            let ready = allocator.preflight(held, inputs)?;

            let state = self.locked(held).expect("original Flat");
            assert_eq!(state.phase, Phase::Open);
            let originals = [
                (state.remove(left.held), left),
                (state.remove(right.held), right),
            ];
            // The exact source and all output owners are preflighted and protected.
            let (retired, [mapping]) = unsafe { conversion::merge_material(held, originals) };
            let [allocation] = unsafe { ready.commit(held, retired) };
            let cell = slot.publish(held, allocation, mapping);
            let output = self
                .locked(held)
                .expect("original Flat")
                .publish_converted(range, cell);
            let result = ConversionReceipt::Merge {
                originals: sources.map(|source| source.held),
                output,
            };
            receipt.finish(held, operation, result);
            Ok(result)
        })?
    }
}
