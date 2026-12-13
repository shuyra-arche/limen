//! Native installation contract for the actual internal translation owner.

use crate::memory::mmu::internal::InternalFormat;
use crate::memory::mmu::treaty::SwitchError;
use crate::model::{InternalAddress, PhysicalAddress};

/// The original local native translation scope. A supported format or a raw
/// control observation does not establish installation authority.
///
/// # Safety
/// Implementations must check the actual current processor and local entry,
/// observe exact controls even when unexpected, and only admit transitions
/// within the original retained scope. Installation and maintenance must
/// perform the actual native writes and required ordering before returning;
/// these operations do not prove remote synchronization or storage retirement.
pub(super) unsafe trait NativeInstallation {
    type Controls: Copy + Eq + core::fmt::Debug;
    type Profile: Copy + Eq + core::fmt::Debug;
    #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
    type Preparation;

    fn check(processor: usize) -> Result<(), SwitchError>;
    fn profile(&self) -> Self::Profile;
    /// # Safety
    /// The caller has established the real native access and processor scope.
    unsafe fn observe() -> Result<Self::Controls, SwitchError>;

    fn physical_root(&self, controls: Self::Controls) -> Option<PhysicalAddress>;
    fn supports(&self, previous: Self::Controls, requested: Self::Controls) -> bool;
    /// A scope may retain a one-shot boot predecessor. Return the exact
    /// replacement controls only after the caller drains the original tree.
    fn boot_predecessor(&self) -> Option<Self::Controls> {
        None
    }
    fn release_boot(&mut self) -> Option<Self::Controls> {
        None
    }

    /// Processor-local flags outside the common translation geometry.
    fn local_flags(_: Self::Controls) -> u8 {
        0
    }
    fn with_local_flags(controls: Self::Controls, _: u8) -> Self::Controls {
        controls
    }

    /// A retained original firmware branch is available only through an
    /// admitted control and its exact predecessor page.
    unsafe fn original_branch(
        &self,
        _: Self::Controls,
        _: InternalFormat,
        _: core::ptr::NonNull<u64>,
        _: usize,
    ) -> Result<u64, SwitchError> {
        Err(SwitchError::Scope)
    }

    /// This switch is valid only under a separately retained upper tree.
    fn supports_owned_lower(&self, _: Self::Controls, _: Self::Controls) -> bool {
        false
    }

    /// Qualify a supplied native input without changing the original machine.
    #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
    fn prepare(&self, previous: Self::Controls, input: Self::Preparation)
    -> Option<Self::Controls>;
    /// Qualify an owned table in the actual native format and retained scope.
    fn prepare_table(
        &self,
        previous: Self::Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Self::Controls>;

    /// A confirmed, already owned predecessor can carry a different
    /// qualification from the first machine installation.
    fn prepare_successor(
        &self,
        previous: Self::Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Self::Controls> {
        self.prepare_table(previous, table, root)
    }
    fn prepare_peer(
        &self,
        previous: Self::Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Self::Controls> {
        self.prepare_successor(previous, table, root)
    }

    /// # Safety
    /// The caller retains both actual roots, original controls and all
    /// necessary mappings. The original effect has already been issued.
    unsafe fn install(&self, requested: Self::Controls);

    /// # Safety
    /// The original local owner has initialized the private table.
    unsafe fn order_table(&self);
    /// # Safety
    /// The caller retains the actual edited tree under its admitted context.
    unsafe fn synchronize_tree(&self);
    /// # Safety
    /// The caller retains the actual edited leaf and its admitted context.
    unsafe fn synchronize_leaf(&self, address: InternalAddress);
    /// # Safety
    /// The requester holds the local instruction scope and the image producer
    /// has published the underlying Normal RAM to the point of unification.
    unsafe fn synchronize_instructions(&self);
}
