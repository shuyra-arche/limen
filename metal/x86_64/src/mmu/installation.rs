//! Local installation and predecessor rules for this translation provider.
use super::Translation;
use metal::memory::mmu::internal::x86_64::context::Controls;
use metal::{
    memory::mmu::{
        internal::{
            InternalFormat,
            control::{Admission, Domain, LocalTranslation},
        },
        treaty::SwitchError,
    },
    model::PhysicalAddress,
    processor::treaty::try_current_processor,
};
unsafe impl LocalTranslation for Translation {
    unsafe fn admit(
        processor: usize,
        request: Admission,
    ) -> Result<(Domain, Controls), SwitchError> {
        Self::check(processor)?;
        let initial = unsafe { Controls::current() };
        initial.pat.ok_or(SwitchError::Scope)?;
        let features = Self::features().ok_or(SwitchError::Scope)?;
        let format = Self::qualify(initial, features).ok_or(SwitchError::Scope)?;
        // The caller retains authority for every admitted User branch.
        let format = unsafe { format.with_user_branches(request.user_branches) };
        Ok((Domain { format, boot: None }, initial))
    }
    fn check(processor: usize) -> Result<(), SwitchError> {
        use metal::processor::description::x86_64::status;
        let flags = Self::flags();
        if !status::Flags::from_bits(flags).interrupts_masked()
            || try_current_processor().is_none_or(|here| here.get() != processor)
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }
    unsafe fn observe() -> Result<Controls, SwitchError> {
        Ok(unsafe { Controls::current() })
    }
    fn physical_root(_: &Domain, controls: Controls) -> Option<PhysicalAddress> {
        Some(Self::root(controls))
    }
    fn local_flags(controls: Controls) -> u8 {
        (controls.cr4 & ((1 << 3) | (1 << 6))) as u8
    }
    fn with_local_flags(mut controls: Controls, flags: u8) -> Controls {
        controls.cr4 = (controls.cr4 & !((1 << 3) | (1 << 6))) | usize::from(flags);
        controls
    }
    unsafe fn original_branch(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        original: core::ptr::NonNull<u64>,
        index: usize,
    ) -> Result<u64, SwitchError> {
        if index >= 512 || original.as_ptr().addr() != previous.cr3 || previous.cr3 == 0 {
            return Err(SwitchError::Scope);
        }
        // A volatile scalar observation, not an exclusive byte reference:
        // hardware may update Accessed on the retained original root.
        let entry = unsafe { original.as_ptr().add(index).read_volatile() };
        if table.profile() != Some(scope.format) {
            return Err(SwitchError::Scope);
        }
        table
            .inherited(PhysicalAddress::new(previous.cr3 as u64), entry)
            .ok_or(SwitchError::Scope)
    }
    fn supports(scope: &Domain, previous: Controls, requested: Controls) -> bool {
        Self::with_root(scope.format, previous, Self::root(requested)) == Some(requested)
    }
    fn prepare(scope: &Domain, previous: Controls, root: PhysicalAddress) -> Option<Controls> {
        Self::with_root(scope.format, previous, root)
    }
    fn prepare_table(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        if table.profile() != Some(scope.format)
            || Self::physical_root(scope, previous) == Some(root)
        {
            return None;
        }
        Self::prepare(scope, previous, root)
    }
    unsafe fn install(_: &Domain, next: Controls) {
        unsafe { super::install_root(next.cr3) };
    }
}
