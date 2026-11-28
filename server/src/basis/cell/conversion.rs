//! Replace quiescent ordinary Cells while preserving their retained RAM.

use core::{marker::PhantomData, ptr};

use limen_treaty::model::{ByteLength, PhysicalRange};

use super::{
    AccessId, AccessStore, Admission, Cell, CellId, CellRef, CellSlot, Error, Generation,
    MaintenanceId, MaintenanceRequestId, Record, Role, State, Storage, TurnAccess, TurnPlan,
};
use crate::{
    basis::{
        flat::{FlatPermit, HeldAt},
        pend::RootHolding,
    },
    metal::memory::{
        access::treaty::ram::RetainedRange,
        allocator::treaty::{Allocation, ConversionInput, Retired},
    },
};

/// The exact maintenance boundary that makes an old Holding eligible for
/// conversion. Flat independently checks the original disposition authority.
#[derive(Clone, Copy)]
pub struct ConversionSource {
    pub held: HeldAt,
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub request: MaintenanceRequestId,
    pub control: RootHolding<FlatPermit>,
}

impl ConversionSource {
    pub(in crate::basis) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        self.request.plan(plan);
        self.control.plan(plan);
    }
}

impl CellRef {
    /// Sample the original source for allocator discovery outside the joint
    /// Turn. This snapshot neither controls the Cell nor retires an allocation.
    pub(in crate::basis) fn conversion_input(self) -> Result<ConversionInput, Error> {
        self.slot.0.acquire(|state| {
            let (allocation, _) = retained(state, self)?;
            Ok(allocation.conversion_input())
        })?
    }
}

fn retained(
    state: &State,
    original: CellRef,
) -> Result<(&Allocation, &RetainedRange<'static>), Error> {
    if state.generation != Some(original.id.generation) {
        return Err(Error::Scope);
    }
    let record = state.cell.as_ref().ok_or(Error::Scope)?;
    if record.role != Role::Ordinary || record.allocation.id() != original.allocation {
        return Err(Error::Scope);
    }
    let Storage::Retained(storage) = &record.storage else {
        return Err(Error::Access);
    };
    if storage.physical() != original.physical || record.allocation.physical() != original.physical
    {
        return Err(Error::Scope);
    }
    Ok((&record.allocation, storage))
}

pub(in crate::basis) fn check_split(
    held: &mut TurnAccess<'_>,
    (original, source): (CellRef, ConversionSource),
    offset: ByteLength,
    [left, right]: [PhysicalRange; 2],
) -> Result<[ConversionInput; 1], Error> {
    original.check_conversion(held, source)?;
    let state = held.access(&original.slot.0).expect("original Cell");
    let (allocation, storage) = retained(state, original)?;
    if storage.split_ranges(offset) != Some((left, right)) {
        return Err(Error::Scope);
    }
    Ok([allocation.conversion_input()])
}

pub(in crate::basis) fn check_merge(
    held: &mut TurnAccess<'_>,
    [(left, left_source), (right, right_source)]: [(CellRef, ConversionSource); 2],
    output: PhysicalRange,
) -> Result<[ConversionInput; 2], Error> {
    left.check_conversion(held, left_source)?;
    right.check_conversion(held, right_source)?;
    let (left_state, right_state) = held
        .access_pair(&left.slot.0, &right.slot.0)
        .ok_or(Error::Scope)?;
    let (left_allocation, left_range) = retained(left_state, left)?;
    let (right_allocation, right_range) = retained(right_state, right)?;
    if left_range.merged_range(right_range) != Some(output) {
        return Err(Error::Scope);
    }
    Ok([
        left_allocation.conversion_input(),
        right_allocation.conversion_input(),
    ])
}

fn take_material(
    held: &mut TurnAccess<'_>,
    (cell, source): (Cell, ConversionSource),
) -> (Retired, RetainedRange<'static>) {
    cell.0.finish_conversion(held, source);
    let state = held.access(&cell.slot().0).expect("preflighted input Cell");
    let Record {
        allocation,
        storage,
        ..
    } = state.cell.take().expect("original conversion material");
    let Storage::Retained(storage) = storage else {
        unreachable!("quiescent ordinary Cell retained its storage");
    };
    // The exact synchronized round excluded every original access. Its
    // irrevocable exit occurred while the original locks remain held.
    (unsafe { allocation.retire() }, storage)
}

/// Consume the exact old Cell and record Converted at its original request.
///
/// # Safety
/// The same joint Turn must still hold after successful split and allocator
/// preflight. The caller must publish the converted allocations, storage and
/// new dispositions in this Turn without further fallible steps.
pub(in crate::basis) unsafe fn split_material(
    held: &mut TurnAccess<'_>,
    original: (Cell, ConversionSource),
    offset: ByteLength,
) -> ([Retired; 1], [RetainedRange<'static>; 2]) {
    let (allocation, storage) = take_material(held, original);
    let (left, right) = storage
        .split(offset)
        .unwrap_or_else(|_| unreachable!("preflighted retained split"));
    ([allocation], [left, right])
}

/// Consume both exact old Cells and record Converted at each original request.
///
/// # Safety
/// The same joint Turn must still hold after successful merge and allocator
/// preflight. The caller must publish the converted allocation, storage and
/// new disposition in this Turn without further fallible steps.
pub(in crate::basis) unsafe fn merge_material(
    held: &mut TurnAccess<'_>,
    [left, right]: [(Cell, ConversionSource); 2],
) -> ([Retired; 2], [RetainedRange<'static>; 1]) {
    let (left_allocation, left_storage) = take_material(held, left);
    let (right_allocation, right_storage) = take_material(held, right);
    let storage = left_storage
        .merge(right_storage)
        .unwrap_or_else(|_| unreachable!("preflighted retained merge"));
    ([left_allocation, right_allocation], [storage])
}

/// The next identity of one distinct prepaid Cell output slot. It is usable
/// only during the joint Turn in which that slot was preflighted.
pub(in crate::basis) struct ConversionOutput<'held> {
    slot: &'static CellSlot,
    id: CellId,
    turn: PhantomData<&'held mut ()>,
}

pub(in crate::basis) fn check_outputs<'held, const OUT: usize>(
    held: &mut TurnAccess<'held>,
    slots: [&'static CellSlot; OUT],
) -> Result<[ConversionOutput<'held>; OUT], Error> {
    let mut outputs = [const { None }; OUT];
    for (index, slot) in slots.iter().copied().enumerate() {
        if slots[..index].iter().any(|prior| ptr::eq(*prior, slot)) {
            return Err(Error::Scope);
        }
        let state = held.access(&slot.0).ok_or(Error::Scope)?;
        if state.cell.is_some() {
            return Err(Error::Occupied);
        }
        if !matches!(state.accesses, AccessStore::Ordinary(_)) || !state.accesses.is_empty() {
            return Err(Error::Scope);
        }
        let generation = Generation::next(state.generation).ok_or(Error::Exhausted)?;
        outputs[index] = Some(ConversionOutput {
            slot,
            id: CellId {
                slot: ptr::from_ref(slot).addr(),
                generation,
            },
            turn: PhantomData,
        });
    }
    Ok(outputs.map(|output| output.expect("preflighted Cell output")))
}

impl<'held> ConversionOutput<'held> {
    /// Install the new physical Cell without clearing bytes or publishing a
    /// first byte-access grant. Old grants address only the old generation.
    pub(in crate::basis) fn publish(
        self,
        held: &mut TurnAccess<'held>,
        allocation: Allocation,
        storage: RetainedRange<'static>,
    ) -> Cell {
        let state = held.access(&self.slot.0).expect("preflighted output Cell");
        assert!(state.cell.is_none() && state.accesses.is_empty());
        assert_eq!(Generation::next(state.generation), Some(self.id.generation));
        let physical = allocation.physical();
        assert_eq!(storage.physical(), physical);
        let original = CellRef {
            slot: self.slot,
            id: self.id,
            allocation: allocation.id(),
            physical,
        };
        state.cell = Some(Record {
            allocation,
            storage: Storage::Retained(storage),
            role: Role::Ordinary,
            admission: Admission::Open,
            last_maintenance: None,
        });
        state.generation = Some(self.id.generation);
        Cell(original)
    }
}
