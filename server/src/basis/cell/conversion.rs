//! Replace quiescent ordinary Cells while preserving their retained RAM.

use core::{marker::PhantomData, ptr};

use limen_treaty::model::PhysicalRange;

use super::{
    AccessId, Admission, Cell, CellId, CellRef, CellSlot, ControlRef, Error, Generation,
    MaintenanceId, OrdinaryMaterial, OrdinaryRecord, Role, State, TurnAccess,
};
use crate::metal::memory::{
    access::treaty::ram::{RetainedRange, RetainedSnapshot},
    allocator::treaty::{Allocation, ConversionInput, MAX_CONVERSION_PARTS, Retired},
};

/// The exact maintenance boundary that makes an old Holding eligible for
/// conversion. Flat independently checks the original disposition authority.
#[derive(Clone, Copy)]
pub(in crate::basis) struct ConversionSource {
    pub round: MaintenanceId,
    pub after: Option<AccessId>,
    pub control: ControlRef,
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
    let record = state.ordinary()?.record.as_ref().ok_or(Error::Scope)?;
    if record.allocation.id() != original.allocation {
        return Err(Error::Scope);
    }
    let OrdinaryMaterial::Retained(storage) = &record.storage else {
        return Err(Error::Access);
    };
    if storage.physical() != original.physical || record.allocation.physical() != original.physical
    {
        return Err(Error::Scope);
    }
    Ok((&record.allocation, storage))
}

pub(in crate::basis) fn check_split_many<const OUT: usize>(
    held: &mut TurnAccess<'_>,
    (original, source): (CellRef, ConversionSource),
    expected_outputs: [PhysicalRange; OUT],
) -> Result<[ConversionInput; 1], Error> {
    if !(2..=MAX_CONVERSION_PARTS).contains(&OUT) {
        return Err(Error::Scope);
    }
    original.check_conversion(held, source)?;
    let state = held.access(&original.slot.0).expect("original Cell");
    let (allocation, storage) = retained(state, original)?;
    if !storage.partitions(&expected_outputs) {
        return Err(Error::Scope);
    }
    Ok([allocation.conversion_input()])
}

pub(in crate::basis) fn check_merge_many<const IN: usize>(
    held: &mut TurnAccess<'_>,
    originals: [(CellRef, ConversionSource); IN],
    expected_output: PhysicalRange,
) -> Result<[ConversionInput; IN], Error> {
    if !(2..=MAX_CONVERSION_PARTS).contains(&IN) {
        return Err(Error::Scope);
    }
    let mut inputs = [None; IN];
    let mut extent: Option<RetainedSnapshot> = None;
    for (input, (original, source)) in inputs.iter_mut().zip(originals) {
        original.check_conversion(held, source)?;
        let state = held.access(&original.slot.0).expect("original Cell");
        let (allocation, storage) = retained(state, original)?;
        let part = storage.snapshot();
        // The same Turn protects both the prior snapshot and this input.
        // Strict endpoint ordering also rejects duplicate Cell extents.
        extent = Some(match extent {
            Some(prefix) => prefix.append(part).ok_or(Error::Scope)?,
            None => part,
        });
        *input = Some(allocation.conversion_input());
    }
    if extent.map(RetainedSnapshot::physical) != Some(expected_output) {
        return Err(Error::Scope);
    }
    Ok(inputs.map(|input| input.expect("each original conversion input was checked")))
}

fn take_material(
    held: &mut TurnAccess<'_>,
    (cell, source): (Cell, ConversionSource),
) -> (Retired, RetainedRange<'static>) {
    cell.0.finish_conversion(held, source);
    let state = held.access(&cell.slot().0).expect("preflighted input Cell");
    let OrdinaryRecord {
        allocation,
        storage,
        ..
    } = state
        .ordinary_mut()
        .expect("original ordinary Cell")
        .record
        .take()
        .expect("original conversion material");
    let OrdinaryMaterial::Retained(storage) = storage else {
        unreachable!("quiescent ordinary Cell retained its storage");
    };
    // The exact synchronized round excluded every original access. Its
    // irrevocable exit occurred while the original locks remain held.
    (unsafe { allocation.retire() }, storage)
}

/// Consume the old Cell and retain each of the exact preflighted outputs.
///
/// # Safety
/// Successful split and allocator preflight for these exact outputs must
/// still be protected by the same joint Turn, through publication of every
/// converted allocation and retained extent.
pub(in crate::basis) unsafe fn split_material_many<const OUT: usize>(
    held: &mut TurnAccess<'_>,
    original: (Cell, ConversionSource),
    expected_outputs: [PhysicalRange; OUT],
) -> ([Retired; 1], [RetainedRange<'static>; OUT]) {
    assert!((2..=MAX_CONVERSION_PARTS).contains(&OUT));
    let (allocation, storage) = take_material(held, original);
    let outputs = storage
        .split_many(expected_outputs)
        .unwrap_or_else(|_| unreachable!("preflighted retained partition"));
    ([allocation], outputs)
}

/// Consume the old Cells and retain their one ordered, checked union.
///
/// # Safety
/// The same joint Turn must still protect the exact ordered originals and
/// successful allocator preflight through publication of the converted
/// allocation and retained extent.
pub(in crate::basis) unsafe fn merge_material_many<const IN: usize>(
    held: &mut TurnAccess<'_>,
    originals: [(Cell, ConversionSource); IN],
) -> ([Retired; IN], [RetainedRange<'static>; 1]) {
    assert!((2..=MAX_CONVERSION_PARTS).contains(&IN));
    let mut originals = originals.into_iter();
    let mut storage: Option<RetainedRange<'static>> = None;
    let retired = core::array::from_fn(|_| {
        let original = originals.next().expect("one preflighted input per slot");
        let (allocation, part) = take_material(held, original);
        storage = Some(match storage.take() {
            Some(prefix) => prefix
                .merge(part)
                .unwrap_or_else(|_| unreachable!("preflighted retained union")),
            None => part,
        });
        allocation
    });
    (retired, [storage.expect("preflighted retained inputs")])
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
        let publication = slot.preflight_publication(held, Role::Ordinary)?;
        outputs[index] = Some(ConversionOutput {
            slot,
            id: publication.id,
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
        assert!(!state.occupied() && state.accesses_empty());
        assert_eq!(Generation::next(state.generation), Some(self.id.generation));
        let physical = allocation.physical();
        assert_eq!(storage.physical(), physical);
        let original = CellRef {
            slot: self.slot,
            id: self.id,
            allocation: allocation.id(),
            physical,
        };
        let slot = state.ordinary_mut().expect("preflighted ordinary output");
        slot.record = Some(OrdinaryRecord {
            allocation,
            storage: OrdinaryMaterial::Retained(storage),
            admission: Admission::Open,
            last_maintenance: None,
        });
        state.generation = Some(self.id.generation);
        Cell(original)
    }
}
