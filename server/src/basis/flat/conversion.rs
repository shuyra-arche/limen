//! Original logical and physical dispositions convert in one protected commit.

use core::array;

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::PhysicalAddress,
};

use super::{CareRequestId, FlatId, data::Boundary, result::replay_attempt};
use super::{
    Error, Flat, FlatPermit, FlatRight, HeldAt, HoldingAccess, SlotObservation, TurnAccess,
    TurnLock, TurnMode, TurnPlan, TurnWorkspace,
};
use crate::basis::cell::{CareId, CellStorage, UseId, conversion};
use crate::basis::pend::{HOLDING_PINS, HOLDING_TURNS, HoldingIdentity};
use crate::utils::allocator::treaty::{ConversionInput, MAX_CONVERSION_PARTS};
use crate::utils::identity::treaty::Key;

#[cfg(test)]
#[path = "../../../tests/basis/flat/conversion.rs"]
pub(super) mod tests;

/// Original input terms. A caller presents live authority. A completed
/// conversion retains only the identities needed for exact replay.
#[derive(Clone, Copy)]
pub struct Input<Slot, Access, Control> {
    pub held: Slot,
    pub round: CareId,
    pub after: Option<Access>,
    pub request: CareRequestId,
    pub control: Control,
}

pub type ConversionSource = Input<HeldAt, UseId, HoldingAccess<FlatPermit>>;
type RecordedInput = Input<(PageOffset, Key<()>), Key<()>, HoldingIdentity>;

impl ConversionSource {
    fn boundary(&self) -> Boundary {
        Boundary {
            held: self.held,
            maintenance: self.round,
            after: self.after,
        }
    }

    fn plan(self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.request.plan(plan);
        Ok(self.control.plan(plan)?)
    }

    /// The result preserves one Flat namespace. The checked round owns
    /// the Cell namespace, even after both original positions are reused.
    fn history(self) -> RecordedInput {
        RecordedInput {
            held: self.held.local(),
            round: self.round,
            after: self
                .after
                .map(|id| self.round.position(id).expect("checked round")),
            request: self.request,
            control: self.control.identity(),
        }
    }
}

impl RecordedInput {
    fn matches(&self, flat: FlatId, source: &ConversionSource) -> bool {
        HeldAt::at(flat, self.held) == source.held
            && self.round == source.round
            && self.after.map(|key| self.round.access(key)) == source.after
            && self.request == source.request
            && self.control == source.control.identity()
    }
}

/// One result shape. The public projection names only the original Slots.
/// The prepaid position retains their exact requests and maintenance
/// boundaries until acknowledgement, even after all inputs have left.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConversionReceipt<const N: usize = 2, Original = HeldAt, Output = SlotObservation> {
    Split {
        original: Original,
        outputs: [Output; N],
    },
    Merge {
        originals: [Original; N],
        output: Output,
    },
}

type History<const N: usize> = ConversionReceipt<N, RecordedInput, SlotObservation<Key<()>>>;
type Position<const N: usize> = Option<(FlatId, HoldingIdentity, History<N>)>;

impl<const N: usize> History<N> {
    fn receipt(&self, flat: FlatId) -> ConversionReceipt<N> {
        match self {
            Self::Split { original, outputs } => ConversionReceipt::Split {
                original: HeldAt::at(flat, original.held),
                outputs: array::from_fn(|i| outputs[i].observe(flat)),
            },
            Self::Merge { originals, output } => ConversionReceipt::Merge {
                originals: array::from_fn(|i| HeldAt::at(flat, originals[i].held)),
                output: output.observe(flat),
            },
        }
    }

    // The ordered output starts after the first are exactly the admitted
    // cuts. Each output Cell names its supplied storage, even after reuse.
    fn matches_split(
        &self,
        flat: FlatId,
        source: ConversionSource,
        cuts: &[PageOffset],
        slots: &[&CellStorage; N],
    ) -> bool {
        let Self::Split { original, outputs } = self else {
            return false;
        };
        original.matches(flat, &source)
            && cuts
                .iter()
                .copied()
                .eq(outputs.iter().skip(1).map(|part| part.range.start()))
            && outputs
                .iter()
                .zip(slots)
                .all(|(part, slot)| part.cell.names_storage(slot))
    }

    fn matches_merge(
        &self,
        flat: FlatId,
        sources: &[ConversionSource; N],
        slot: &CellStorage,
    ) -> bool {
        let Self::Merge { originals, output } = self else {
            return false;
        };
        output.cell.names_storage(slot)
            && originals
                .iter()
                .zip(sources)
                .all(|(original, source)| original.matches(flat, source))
    }
}

/// A synchronous result needs neither a pending position nor a reader count.
/// Replays compare identities only and never resolve a retired holding.
pub struct FlatConversion<const N: usize = 2>(TurnLock<Position<N>>);

impl<const N: usize> FlatConversion<N> {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    pub fn observe(&self) -> Result<Option<ConversionReceipt<N>>, Error> {
        Ok(self.0.acquire(|result| {
            result
                .as_ref()
                .map(|(flat, _, history)| history.receipt(*flat))
        })?)
    }

    pub fn acknowledge(&self, original: ConversionReceipt<N>) -> Result<(), Error> {
        self.0.acquire(|result| {
            if result
                .as_ref()
                .is_none_or(|(flat, _, history)| history.receipt(*flat) != original)
            {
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
        position: &Position<N>,
        authority: HoldingIdentity,
        matches: impl FnOnce(FlatId, &History<N>) -> bool,
    ) -> Result<Option<ConversionReceipt<N>>, Error> {
        match position {
            None => Ok(None),
            Some((flat, grant, history)) if *grant == authority && matches(*flat, history) => {
                Ok(Some(history.receipt(*flat)))
            }
            Some(_) => Err(Error::Conflict),
        }
    }

    fn replay(
        &self,
        authority: HoldingIdentity,
        matches: impl FnOnce(FlatId, &History<N>) -> bool,
    ) -> Result<Option<ConversionReceipt<N>>, Error> {
        self.0
            .acquire(|position| Self::original(position, authority, matches))?
    }

    fn check(
        &self,
        held: &mut TurnAccess<'_>,
        authority: HoldingIdentity,
        matches: impl FnOnce(FlatId, &History<N>) -> bool,
    ) -> Result<Option<ConversionReceipt<N>>, Error> {
        Self::original(
            held.access(&self.0).expect("original conversion result"),
            authority,
            matches,
        )
    }

    fn finish(
        &self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
        authority: HoldingIdentity,
        history: History<N>,
    ) -> ConversionReceipt<N> {
        let result = held.access(&self.0).expect("original conversion result");
        assert!(result.is_none());
        result.insert((flat, authority, history)).2.receipt(flat)
    }
}

impl<const N: usize> Default for FlatConversion<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    /// Split one complete quiescent Slot at an interior logical page.
    /// The original bytes and accounting remain assigned to the outputs.
    pub fn split(
        &self,
        source: ConversionSource,
        cut: PageOffset,
        outputs: [&'static CellStorage; 2],
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion,
        mode: TurnMode,
    ) -> Result<ConversionReceipt, Error> {
        self.split_many(source, &[cut], outputs, authority, receipt, mode)
    }

    /// Replace one Slot with a bounded set of disjoint ordered outputs.
    /// All cuts, cells and source accounting are covered by one commit.
    pub fn split_many<const N: usize>(
        &self,
        source: ConversionSource,
        cuts: &[PageOffset],
        outputs: [&'static CellStorage; N],
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion<N>,
        mode: TurnMode,
    ) -> Result<ConversionReceipt<N>, Error> {
        if !(2..=MAX_CONVERSION_PARTS).contains(&N) || cuts.len() != N - 1 {
            return Err(Error::Capacity);
        }
        if source.held.flat() != self.id {
            return Err(Error::Scope);
        }
        let grant = authority.identity();
        let matches = |flat, done: &History<N>| done.matches_split(flat, source, cuts, &outputs);
        replay_attempt(
            || receipt.replay(grant, matches),
            || {
                let original_plan = self.prepare_slot(source.held)?;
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
                let mut pins = [const { None }; 2 * HOLDING_PINS];
                let mut plan = workspace.plan_with_pins(&mut pins);
                original_plan.plan(&mut plan);
                source.plan(&mut plan)?;
                for output in outputs {
                    output.plan(&mut plan);
                }
                authority.plan(&mut plan)?;
                receipt.plan(&mut plan);
                allocator.plan(&mut plan)?;
                plan.acquire(mode, |held| {
                    if let Some(done) = receipt.check(held, grant, matches)? {
                        return Ok(done);
                    }
                    self.locked(held)?.admit_ordinary()?;
                    self.check_right(held, source.held, authority.reference(), FlatRight::Split)?;
                    original_plan.cell(held)?;
                    let state = self.locked(held)?;
                    state.original(source.held)?.cell.check_convertible()?;
                    state.check_replacement([source.held], ranges)?;
                    let exit = self.check_controlled_exit(
                        held,
                        cell,
                        source.boundary(),
                        source.request,
                        source.control.into(),
                        super::CareResult::Converted,
                    )?;
                    let inputs = conversion::check_split_many(held, cell, physical)?;
                    let output_slots = conversion::check_outputs(held, outputs)?;
                    let ready = allocator.preflight(held, inputs)?;

                    Self::commit_cell_exit(held, cell, &exit)?;
                    let original = self.consume_maintained(held, exit, None);
                    // All source, Cell, Flat, and resident result checks precede the
                    // first write, and the output slots stay in this same Turn.
                    let (retired, mappings) =
                        unsafe { conversion::split_material_many(held, original, physical) };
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
                        let turn = super::TurnScope::new(held);
                        self.locked(held)
                            .expect("original Flat")
                            .publish_replacement(turn, range, cell)
                    });
                    Ok(receipt.finish(
                        held,
                        self.id,
                        grant,
                        History::Split {
                            original: source.history(),
                            outputs,
                        },
                    ))
                })?
            },
        )
    }

    /// Merge two consecutive quiescent sibling ranges.
    pub fn merge(
        &self,
        sources: [ConversionSource; 2],
        output: &'static CellStorage,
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
        output: &'static CellStorage,
        authority: HoldingAccess<FlatPermit>,
        receipt: &'static FlatConversion<N>,
        mode: TurnMode,
    ) -> Result<ConversionReceipt<N>, Error> {
        if !(2..=MAX_CONVERSION_PARTS).contains(&N) {
            return Err(Error::Capacity);
        }
        if sources.iter().any(|source| source.held.flat() != self.id) {
            return Err(Error::Scope);
        }
        let grant = authority.identity();
        let matches = |flat, done: &History<N>| done.matches_merge(flat, &sources, output);
        replay_attempt(
            || receipt.replay(grant, matches),
            || {
                let mut originals = [None; N];
                let mut allocations = [None; N];
                for (index, source) in sources.iter().enumerate() {
                    let original = self.prepare_slot(source.held)?;
                    allocations[index] = Some(original.reference().conversion_input()?);
                    originals[index] = Some(original);
                }
                let originals = originals.map(|original| original.expect("original Slot"));
                let cells = originals.map(|original| original.reference());
                let allocator = ConversionInput::plan_merge_many(
                    allocations.map(|item| item.expect("original Plot")),
                )?;
                let [physical] = allocator.outputs();

                // Flat, output Cell, conversion receipt, Region, Allowance, and the
                // disposition grant; each input adds a Cell, request, and grant.
                let mut workspace = TurnWorkspace::<
                    { 5 + HOLDING_TURNS + (2 + HOLDING_TURNS) * MAX_CONVERSION_PARTS },
                >::new();
                let mut pins = [const { None }; (MAX_CONVERSION_PARTS + 1) * HOLDING_PINS];
                let mut plan = workspace.plan_with_pins(&mut pins);
                for (original, source) in originals.into_iter().zip(sources) {
                    original.plan(&mut plan);
                    source.plan(&mut plan)?;
                }
                output.plan(&mut plan);
                authority.plan(&mut plan)?;
                receipt.plan(&mut plan);
                allocator.plan(&mut plan)?;
                plan.acquire(mode, |held| {
                    if let Some(done) = receipt.check(held, grant, matches)? {
                        return Ok(done);
                    }
                    self.locked(held)?.admit_ordinary()?;
                    for source in sources {
                        self.check_right(
                            held,
                            source.held,
                            authority.reference(),
                            FlatRight::Merge,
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
                        original.cell.check_convertible()?;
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
                    state.check_replacement(sources.map(|source| source.held), [range])?;
                    let mut exits = [const { None }; N];
                    for (index, source) in sources.iter().enumerate() {
                        exits[index] = Some(self.check_controlled_exit(
                            held,
                            cells[index],
                            source.boundary(),
                            source.request,
                            source.control.into(),
                            super::CareResult::Converted,
                        )?);
                    }
                    let inputs = conversion::check_merge_many(held, cells, physical)?;
                    let [slot] = conversion::check_outputs(held, [output])?;
                    let ready = allocator.preflight(held, inputs)?;

                    let originals = array::from_fn(|index| {
                        let exit = exits[index].take().expect("preflighted exit");
                        Self::commit_cell_exit(held, cells[index], &exit)
                            .expect("all preflighted boundaries remain protected");
                        self.consume_maintained(held, exit, None)
                    });
                    // The exact sources and output owner are preflighted and protected.
                    let (retired, [mapping]) =
                        unsafe { conversion::merge_material_many(held, originals) };
                    let [allocation] = unsafe { ready.commit(held, retired) };
                    let cell = slot.publish(held, allocation, mapping);
                    let turn = super::TurnScope::new(held);
                    let output = self
                        .locked(held)
                        .expect("original Flat")
                        .publish_replacement(turn, range, cell);
                    Ok(receipt.finish(
                        held,
                        self.id,
                        grant,
                        History::Merge {
                            originals: sources.map(ConversionSource::history),
                            output,
                        },
                    ))
                })?
            },
        )
    }
}
