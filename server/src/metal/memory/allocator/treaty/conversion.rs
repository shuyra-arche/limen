use core::{marker::PhantomData, ptr};

use crate::metal::sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace};
use limen_treaty::model::{PhysicalAddress, PhysicalRange};

use super::super::{
    allocation::{AllocationRecord, Phase},
    allowance::AllowanceSlot,
    region::Region,
    returns::ReturnRecord,
};
use super::{Allocation, AllocationId, Allocator, AllowanceId, Error, Retired};

/// An exact observation made from the original linear Allocation. It lets
/// the consumer plan the actual locks without taking the original material.
#[derive(Clone, Copy)]
pub struct ConversionInput {
    source: &'static Allocator,
    id: AllocationId,
    physical: PhysicalRange,
}

impl PartialEq for ConversionInput {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.source, other.source) && self.id == other.id && self.physical == other.physical
    }
}

impl Eq for ConversionInput {}

impl Allocation {
    pub fn conversion_input(&self) -> ConversionInput {
        ConversionInput {
            source: self.source(),
            id: self.id(),
            physical: self.physical(),
        }
    }
}

impl ConversionInput {
    /// Locate the stable Region and original Allowance for a two-output split.
    /// Call before acquiring the joint Turn and revalidate the current inputs
    /// in `Conversion::preflight` before consuming their retirement proofs.
    pub fn plan_split(self, boundary: PhysicalAddress) -> Result<Conversion<1, 2>, Error> {
        let outputs = split_ranges(self.source, self, boundary)?;
        Conversion::discover(self.source, [self], outputs)
    }

    /// Locate the actual source for two consecutive input ranges. The final
    /// preflight checks the independently tracked funding of both originals.
    pub fn plan_merge(self, right: Self) -> Result<Conversion<2, 1>, Error> {
        let outputs = merge_ranges(self, right)?;
        Conversion::discover(self.source, [self, right], outputs)
    }
}

fn split_ranges(
    source: &Allocator,
    input: ConversionInput,
    boundary: PhysicalAddress,
) -> Result<[PhysicalRange; 2], Error> {
    if !boundary.is_aligned(source.config.granule_alignment()) {
        return Err(Error::Layout);
    }
    let (left, right) = input.physical.split(boundary).ok_or(Error::Layout)?;
    Ok([left, right])
}

fn merge_ranges(
    left: ConversionInput,
    right: ConversionInput,
) -> Result<[PhysicalRange; 1], Error> {
    if left.physical.end() != right.physical.start() || left.id.region() != right.id.region() {
        return Err(Error::Range);
    }
    Ok([left
        .physical
        .merge(right.physical)
        .expect("consecutive allocation ranges")])
}

/// The actual Allocator members of a proposed physical conversion. The
/// proposal retains no allocation authority and does not reserve outputs.
pub struct Conversion<const INPUTS: usize, const OUTPUTS: usize> {
    source: &'static Allocator,
    region: &'static Region,
    allowance: AllowanceId,
    slot: &'static TurnLock<AllowanceSlot>,
    inputs: [ConversionInput; INPUTS],
    outputs: [PhysicalRange; OUTPUTS],
}

impl<const INPUTS: usize, const OUTPUTS: usize> Conversion<INPUTS, OUTPUTS> {
    fn discover(
        source: &'static Allocator,
        inputs: [ConversionInput; INPUTS],
        outputs: [PhysicalRange; OUTPUTS],
    ) -> Result<Self, Error> {
        let first = inputs[0];
        if inputs.iter().any(|input| !ptr::eq(source, input.source)) {
            return Err(Error::Stale);
        }
        let region = source.region(first.id.region())?;
        let allowance = region
            .state
            .acquire(|state| state.active_record(first.id, first.physical))??
            .allowance;
        let slot = source.slot(allowance)?;
        Ok(Self {
            source,
            region,
            allowance,
            slot,
            inputs,
            outputs,
        })
    }

    pub fn outputs(&self) -> [PhysicalRange; OUTPUTS] {
        self.outputs
    }

    /// Join the original Region and Allowance to the actual consumer locks.
    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.region.state)
            .map_err(|_| Error::Capacity)?;
        plan.insert(self.slot).map_err(|_| Error::Capacity)
    }

    /// Check original Issued allocations and unused Return positions plus
    /// gross spare capacity for all outputs. Read each input observation
    /// from its original Allocation while the actual consumer is protected.
    /// No Region, Allowance or output state is changed by this check.
    pub fn preflight<'held>(
        &self,
        held: &mut TurnAccess<'held>,
        inputs: [ConversionInput; INPUTS],
    ) -> Result<PreparedConversion<'held, INPUTS, OUTPUTS>, Error> {
        if inputs != self.inputs {
            return Err(Error::Stale);
        }
        let (state, allowance) = held
            .access_pair(&self.region.state, self.slot)
            .ok_or(Error::Protection)?;
        allowance.open(self.allowance)?;
        let mut records = [None; INPUTS];
        for (place, input) in records.iter_mut().zip(inputs) {
            let record = state.active_record(input.id, input.physical)?;
            if record.allowance != self.allowance {
                return Err(Error::Balance);
            }
            if !matches!(state.returns.get(record.retirement.key),
                Some(ReturnRecord::Reserved(original)) if *original == input.id)
            {
                return Err(Error::Stale);
            }
            *place = Some(record);
        }
        state.capacity(OUTPUTS)?;
        Ok(PreparedConversion {
            source: self.source,
            region: self.region,
            allowance: self.allowance,
            inputs,
            records: records.map(|place| place.expect("all conversion inputs checked")),
            outputs: self.outputs,
            turn: PhantomData,
        })
    }
}

/// A successful read-only check for one unchanged joint Turn.
#[must_use]
pub struct PreparedConversion<'held, const INPUTS: usize, const OUTPUTS: usize> {
    source: &'static Allocator,
    region: &'static Region,
    allowance: AllowanceId,
    inputs: [ConversionInput; INPUTS],
    records: [AllocationRecord; INPUTS],
    outputs: [PhysicalRange; OUTPUTS],
    turn: PhantomData<fn(&'held ()) -> &'held ()>,
}

impl<'held, const INPUTS: usize, const OUTPUTS: usize> PreparedConversion<'held, INPUTS, OUTPUTS> {
    /// Consume the exact retired originals and create the output Allocation
    /// and Return identities. No Buddy edit, refund or first-access grant is
    /// produced by this commit.
    ///
    /// # Safety
    /// Supply the exact preflighted retired originals. The original source
    /// state must remain unchanged since preflight. The caller must have
    /// preflighted the actual output ownership and publication, and must
    /// install all results in their durable owners before this Turn ends.
    pub unsafe fn commit(
        self,
        held: &mut TurnAccess<'held>,
        originals: [Retired; INPUTS],
    ) -> [Allocation; OUTPUTS] {
        assert!(originals.each_ref().map(|item| item.0.conversion_input()) == self.inputs);
        let state = held.access(&self.region.state).expect("conversion Region");
        let mut allocations = [const { None }; OUTPUTS];
        let mut returns = [const { None }; OUTPUTS];
        state
            .allocations
            .reserve_many(&mut allocations)
            .expect("preflighted output Allocation slots");
        state
            .returns
            .reserve_many(&mut returns)
            .expect("preflighted output Return positions");
        let output = core::array::from_fn(|index| {
            let physical = self.outputs[index];
            let id = state.publish_record(
                allocations[index]
                    .take()
                    .expect("output Allocation reservation"),
                returns[index].take().expect("output Return reservation"),
                physical,
                self.allowance,
                Phase::Issued,
            );
            Allocation::issued(self.source, id, physical, None)
        });
        for (input, record) in originals.into_iter().zip(self.records) {
            state.settle_reserved(input.0.id(), record);
        }
        output
    }
}

impl Allocator {
    /// Convert one retired physical disposition into two independent ones.
    /// The original and both receiving positions stay intact on rejection.
    ///
    /// # Safety
    ///
    /// The receivers must be the actual durable positions of the new owners.
    /// The calling domain must have completed its original access and close
    /// handoff, with no additional shared role requiring this commit.
    pub unsafe fn split(
        &'static self,
        input: Retired,
        boundary: PhysicalAddress,
        receivers: &mut [Option<Allocation>; 2],
        mode: TurnMode,
    ) -> Result<(), (Retired, Error)> {
        let snapshot = input.0.conversion_input();
        let outputs = match split_ranges(self, snapshot, boundary) {
            Ok(outputs) => outputs,
            Err(error) => return Err((input, error)),
        };
        let mut originals = [Some(input)];
        unsafe { self.convert([snapshot], outputs, &mut originals, receivers, mode) }
            .map_err(|error| (originals[0].take().expect("unchanged original"), error))
    }

    /// Merge consecutive input dispositions without rewriting Buddy or
    /// changing their original funding. The output has its own prepaid return.
    ///
    /// # Safety
    ///
    /// The receiver must be the actual durable position of the new owner.
    /// Both calling domains must have completed the original close handoff,
    /// with no additional shared role requiring this commit.
    pub unsafe fn merge(
        &'static self,
        left: Retired,
        right: Retired,
        receiver: &mut Option<Allocation>,
        mode: TurnMode,
    ) -> Result<(), (Retired, Retired, Error)> {
        let snapshots = [left.0.conversion_input(), right.0.conversion_input()];
        let outputs = match merge_ranges(snapshots[0], snapshots[1]) {
            Ok(outputs) => outputs,
            Err(error) => return Err((left, right, error)),
        };
        let mut originals = [Some(left), Some(right)];
        let result = unsafe {
            self.convert(
                snapshots,
                outputs,
                &mut originals,
                core::array::from_mut(receiver),
                mode,
            )
        };
        result.map_err(|error| {
            let [left, right] = originals;
            (
                left.expect("unchanged left input"),
                right.expect("unchanged right input"),
                error,
            )
        })
    }

    unsafe fn convert<const INPUTS: usize, const OUTPUTS: usize>(
        &'static self,
        snapshots: [ConversionInput; INPUTS],
        outputs: [PhysicalRange; OUTPUTS],
        originals: &mut [Option<Retired>; INPUTS],
        receivers: &mut [Option<Allocation>; OUTPUTS],
        mode: TurnMode,
    ) -> Result<(), Error> {
        if receivers.iter().any(Option::is_some) {
            return Err(Error::Receiver);
        }
        let conversion = Conversion::discover(self, snapshots, outputs)?;
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        conversion.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let prepared = conversion.preflight(held, snapshots)?;
            let originals = core::array::from_fn(|index| {
                originals[index].take().expect("preflighted original")
            });
            let outputs = unsafe { prepared.commit(held, originals) };
            for (receiver, output) in receivers.iter_mut().zip(outputs) {
                *receiver = Some(output);
            }
            Ok(())
        })?
    }
}
