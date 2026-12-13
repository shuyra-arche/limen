//! Local installation and predecessor rules for this translation provider.
use super::Translation;
use metal::memory::mmu::internal::riscv64::{context::Context, format::Format};
use metal::processor::description::riscv64::status::Status;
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
    unsafe fn admit(hart: usize, request: Admission) -> Result<(Domain, Context), SwitchError> {
        let boot = request.original;
        if boot.is_some_and(|original| original.mode() != Some(Format::Sv39)) {
            return Err(SwitchError::Scope);
        }
        Self::check(hart)?;
        let scope = Domain {
            format: request.maximum,
            boot,
        };
        let current = Context::current().ok_or(SwitchError::Current)?;
        if boot.is_some_and(|original| original != current) {
            return Err(SwitchError::Current);
        }
        if !Self::supports(&scope, current, current) {
            return Err(SwitchError::Scope);
        }
        Ok((scope, current))
    }
    fn check(hart: usize) -> Result<(), SwitchError> {
        if try_current_processor().is_none_or(|binding| binding.get() != hart)
            || !Status::from_bits(crate::processor::startup::status()).masked()
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }
    unsafe fn observe() -> Result<Context, SwitchError> {
        // Preserve actual readback, including unsupported values. Even an
        // unexpected read leaves the original pending operation intact.
        Ok(Context::observed(unsafe { super::read_context() }))
    }
    fn physical_root(_: &Domain, context: Context) -> Option<PhysicalAddress> {
        context.root()
    }
    fn supports(scope: &Domain, _previous: Context, requested: Context) -> bool {
        requested == Context::BARE
            || requested
                .mode()
                .is_some_and(|mode| scope.format.supports(mode))
    }
    fn prepare(scope: &Domain, previous: Context, input: Context) -> Option<Context> {
        Self::supports(scope, previous, input).then_some(input)
    }
    fn prepare_table(
        scope: &Domain,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        let format = table.profile::<Format>()?;
        if previous != Context::BARE
            && (scope.boot != Some(previous)
                || previous.mode() != Some(format)
                || previous.root() == Some(root))
        {
            return None;
        }
        Self::prepare(scope, previous, Context::paged(format, root)?)
    }
    fn prepare_successor(
        scope: &Domain,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        let format = table.profile::<Format>()?;
        if previous.mode() != Some(format) || previous.root() == Some(root) {
            return None;
        }
        Self::prepare(scope, previous, Context::paged(format, root)?)
    }
    fn boot_predecessor(scope: &Domain) -> Option<Context> {
        scope.boot
    }
    fn release_boot(scope: &mut Domain) -> Option<Context> {
        scope.boot.take().map(|_| Context::BARE)
    }
    unsafe fn install(_: &Domain, next: Context) {
        unsafe { super::install_context(next.bits()) };
    }
}
