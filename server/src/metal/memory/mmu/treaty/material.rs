//! Material retained for an exact owned translation table node.

use core::mem::MaybeUninit;
use core::ptr::NonNull;
use limen_treaty::model::PhysicalRange;

use crate::metal::{
    memory::allocator::treaty::{AllocationId, Retired},
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

use super::super::table::{TableError, TableId};

pub struct TableMaterialInfo<Id, Slot: 'static> {
    pub identity: Id,
    pub physical: PhysicalRange,
    pub allocation: AllocationId,
    pub slot: &'static Slot,
}

/// One original admitted table page and its separately staged first use.
///
/// # Safety
/// Preparation and acceptance must retain the original table-specific access
/// and ownership. Implementations preserve the unique material and its exact
/// retirement. Returned bytes correspond to the original accepted page and
/// match the actual private or hardware-visible state. Joint access must
/// borrow from the supplied Turn and verify the original material lock.
/// Ending that borrow leaves the retained page and its protection intact
/// until the original joint Turn ends.
pub unsafe trait TableMaterial: Sized + 'static {
    type Id: Copy + Eq;
    type Slot: 'static;
    type Error: Copy + core::fmt::Debug;
    type Prepared;
    type Turn<'held>;

    fn info(&self) -> TableMaterialInfo<Self::Id, Self::Slot>;
    fn prepared_info(prepared: &Self::Prepared) -> TableMaterialInfo<Self::Id, Self::Slot>;
    fn plan<'a>(slot: &'a Self::Slot, plan: &mut TurnPlan<'a, '_>);
    fn together<'held, Owner>(
        slot: &'held Self::Slot,
        held: &'held mut TurnAccess<'_>,
        owner: &'held TurnLock<Owner>,
    ) -> (&'held mut Owner, Self::Turn<'held>);

    fn prepare(prepared: &mut Self::Prepared, held: &mut Self::Turn<'_>)
    -> Result<(), Self::Error>;
    fn accept(
        prepared: Self::Prepared,
        held: &mut Self::Turn<'_>,
    ) -> Result<Self, (Self::Prepared, TableError<Self::Error>)>;
    fn shut(prepared: &mut Self::Prepared);
    fn bytes<'held>(
        &self,
        held: &'held mut Self::Turn<'_>,
    ) -> Result<&'held mut [MaybeUninit<u8>], Self::Error>;
    fn freeze(&self, held: &mut Self::Turn<'_>) -> Result<(), Self::Error>;

    /// # Safety
    /// The original owner has excluded actual hardware traversal and every
    /// conflicting reference to this retained page.
    unsafe fn thaw(&self, held: &mut Self::Turn<'_>) -> Result<(), Self::Error>;

    /// # Safety
    /// Use only while the exact page remains protected and retained. The
    /// configured backend governs native descriptor width and atomicity.
    unsafe fn live(
        &self,
        held: &mut Self::Turn<'_>,
    ) -> Result<NonNull<[MaybeUninit<u8>]>, Self::Error>;

    /// # Safety
    /// Hardware, software borrows and ordinary uses of this page have ended.
    unsafe fn retire(
        &self,
        held: &mut Self::Turn<'_>,
        node: TableId,
    ) -> Result<Retired, Self::Error>;
    fn abort(
        prepared: &Self::Prepared,
        held: &mut Self::Turn<'_>,
        node: TableId,
    ) -> Result<Retired, Self::Error>;
}

#[cfg(test)]
#[path = "../../../../../tests/metal/memory/mmu/material.rs"]
mod tests;
