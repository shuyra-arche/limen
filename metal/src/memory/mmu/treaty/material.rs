//! Material retained for an exact owned translation table node.

use crate::model::PhysicalRange;
use core::mem::MaybeUninit;
use core::ptr::NonNull;

use super::super::table::{TableError, TableId};

/// Failure to protect the complete set of original table and material owners.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AcquireError {
    Empty,
    Capacity,
    Context,
    Busy,
}

pub struct TableMaterialInfo<Id, Slot: 'static, Allocation> {
    pub identity: Id,
    pub physical: PhysicalRange,
    pub allocation: Allocation,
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
    type Allocation: Copy + Eq;
    type Retired;
    type Receipt;
    type Mode: Copy;
    type Lock<T>;
    type Plan<'object, 'work>
    where
        'object: 'work;
    type Workspace<'object, const N: usize>;
    type Access<'held>;

    // Lock storage and the protected borrow belong to the material provider.
    // Every included member must remain locked for the whole callback.
    fn lock<T>(value: T) -> Self::Lock<T>;
    fn with_lock<T, R>(
        lock: &Self::Lock<T>,
        apply: impl FnOnce(&mut T) -> R,
    ) -> Result<R, AcquireError>;
    fn workspace<'a, const N: usize>() -> Self::Workspace<'a, N>;
    fn start_plan<'a: 'w, 'w, const N: usize>(
        space: &'w mut Self::Workspace<'a, N>,
    ) -> Self::Plan<'a, 'w>;
    fn include<'a, T>(plan: &mut Self::Plan<'a, '_>, lock: &'a Self::Lock<T>) -> Option<()>;
    fn acquire<R>(
        plan: Self::Plan<'_, '_>,
        mode: Self::Mode,
        apply: impl for<'held> FnOnce(&mut Self::Access<'held>) -> R,
    ) -> Result<R, AcquireError>;
    fn access<'a, T>(held: &'a mut Self::Access<'_>, lock: &'a Self::Lock<T>) -> Option<&'a mut T>;
    fn pair<'a, T>(
        held: &'a mut Self::Access<'_>,
        first: &'a Self::Lock<T>,
        second: &'a Self::Lock<T>,
    ) -> Option<(&'a mut T, &'a mut T)>;

    /// # Safety
    /// All consumers of this exact retired material have been excluded.
    /// Rejection must return the original material and leave the receipt vacant.
    unsafe fn begin_return(
        material: Self::Retired,
        receipt: &mut Option<Self::Receipt>,
    ) -> Result<(), (Self::Retired, Self::Error)>;
    fn finish_return(
        receipt: &Self::Receipt,
        mode: Self::Mode,
    ) -> Result<(Self::Allocation, PhysicalRange), Self::Error>;
    fn acknowledge(receipt: &Self::Receipt) -> Result<(), Self::Error>;

    fn info(&self) -> TableMaterialInfo<Self::Id, Self::Slot, Self::Allocation>;
    fn prepared_info(
        prepared: &Self::Prepared,
    ) -> TableMaterialInfo<Self::Id, Self::Slot, Self::Allocation>;
    fn plan<'a>(slot: &'a Self::Slot, plan: &mut Self::Plan<'a, '_>);
    fn together<'held, Owner>(
        slot: &'held Self::Slot,
        held: &'held mut Self::Access<'_>,
        owner: &'held Self::Lock<Owner>,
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
    ) -> Result<Self::Retired, Self::Error>;
    fn abort(
        prepared: &Self::Prepared,
        held: &mut Self::Turn<'_>,
        node: TableId,
    ) -> Result<Self::Retired, Self::Error>;
}
