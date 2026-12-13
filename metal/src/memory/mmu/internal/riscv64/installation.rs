//! Local Hart translation control through the supervisor SATP register.

use crate::memory::mmu::internal::{InternalFormat, native_installation::NativeInstallation};

use crate::memory::mmu::native_ops::{maintenance, root_register};
use crate::model::PhysicalAddress;

use super::{
    context::Context,
    description::{MaximumMode, RiscvMmu},
};
use crate::{
    memory::mmu::treaty::{Context as PreparedContext, LocalContext, SwitchError},
    processor::{executor::riscv64::entry::status, treaty::try_current_processor},
};

impl Context {
    pub fn current() -> Option<Self> {
        Self::from_bits(read())
    }
}

/// Bind the original Hart's ASID-zero SATP installation authority.
///
/// # Safety
/// The caller controls SATP exclusively on this described Hart and
/// establishes the actual supervisor environment. Preserve this
/// qualification through all switches and old translation obligations.
pub unsafe fn admit_context(description: RiscvMmu<'_>) -> Result<LocalContext<'_>, SwitchError> {
    unsafe { admit(description, None) }
}

/// Bind the exact live early root as predecessor of the first owned root.
///
/// # Safety
/// The caller owns the original boot root and the entire local SATP scope.
/// The root and every live reference in the original tree remain retained
/// until replacement is confirmed and independently settled. The caller
/// establishes continuity of the actual code, stacks, handlers and working
/// data under both roots. A numeric context is not that qualification.
pub unsafe fn admit_boot_successor(
    description: RiscvMmu<'_>,
    original: Context,
) -> Result<LocalContext<'_>, SwitchError> {
    if original.mode() != Some(super::format::Format::Sv39) {
        return Err(SwitchError::Scope);
    }
    unsafe { admit(description, Some(original)) }
}

unsafe fn admit(
    description: RiscvMmu<'_>,
    boot: Option<Context>,
) -> Result<LocalContext<'_>, SwitchError> {
    let hart = usize::try_from(description.hart()).map_err(|_| SwitchError::Scope)?;
    NativeRoot::check(hart)?;
    let native = NativeRoot { description, boot };
    let current = Context::current().ok_or(SwitchError::Current)?;
    if boot.is_some_and(|original| original != current) {
        return Err(SwitchError::Current);
    }
    if !native.supports(current, current) {
        return Err(SwitchError::Scope);
    }
    Ok(LocalContext::bind(hart, native, current))
}

pub(in crate::memory::mmu) struct NativeRoot<'a> {
    description: RiscvMmu<'a>,
    boot: Option<Context>,
}

unsafe impl NativeInstallation for NativeRoot<'_> {
    type Controls = Context;
    type Profile = MaximumMode;
    type Preparation = Context;

    fn boot_predecessor(&self) -> Option<Context> {
        self.boot
    }
    fn release_boot(&mut self) -> Option<Context> {
        self.boot.take().map(|_| Context::BARE)
    }

    fn check(hart: usize) -> Result<(), SwitchError> {
        if try_current_processor().is_none_or(|binding| binding.get() != hart) || !status().masked()
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }

    fn profile(&self) -> MaximumMode {
        self.description.maximum()
    }

    unsafe fn observe() -> Result<Context, SwitchError> {
        // Preserve actual readback, including unsupported values. Even an
        // unexpected read leaves the original pending operation intact.
        Ok(Context(read()))
    }

    fn physical_root(&self, context: Context) -> Option<PhysicalAddress> {
        context.root()
    }

    fn supports(&self, _previous: Context, requested: Context) -> bool {
        requested == Context::BARE
            || requested
                .mode()
                .is_some_and(|mode| self.profile().supports(mode))
    }

    fn prepare(&self, previous: Context, input: Context) -> Option<Context> {
        self.supports(previous, input).then_some(input)
    }

    fn prepare_successor(
        &self,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        let format = table.profile::<super::format::Format>()?;
        if previous.mode() != Some(format) || previous.root() == Some(root) {
            return None;
        }
        self.prepare(previous, Context::paged(format, root)?)
    }

    fn prepare_table(
        &self,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        let format = table.profile::<super::format::Format>()?;
        if previous != Context::BARE
            && (self.boot != Some(previous)
                || previous.mode() != Some(format)
                || previous.root() == Some(root))
        {
            return None;
        }
        self.prepare(previous, Context::paged(format, root)?)
    }

    unsafe fn order_table(&self) {
        unsafe { maintenance().order_table() };
    }

    unsafe fn synchronize_tree(&self) {
        unsafe { maintenance().synchronize_tree() };
    }

    unsafe fn synchronize_instructions(&self) {
        unsafe { maintenance().synchronize_instructions() };
    }

    unsafe fn synchronize_leaf(&self, address: crate::model::InternalAddress) {
        unsafe { maintenance().synchronize_leaf(address.get()) };
    }

    unsafe fn install(&self, next: Context) {
        unsafe { root_register().install(next.bits()) };
    }
}

fn read() -> u64 {
    unsafe { root_register().read() }
}

impl LocalContext<'_> {
    /// Qualify the exact retained Bare or ASID-zero paged context.
    ///
    /// # Safety
    /// The original owner supplies this exact context and has checked
    /// access continuity, table visibility and the native scope conditions.
    pub unsafe fn prepare_context(&self, next: Context) -> Result<PreparedContext, SwitchError> {
        self.prepare_native(next)
    }
}

impl crate::memory::mmu::internal::user_buffer::UserBuffer for NativeRoot<'_> {
    const SUPPORTED: bool = true;

    fn appoint<const N: usize, M: crate::memory::mmu::treaty::TableMaterial>(
        usage: &crate::memory::mmu::internal::Usage<'_, '_, M>,
        (address, owned): (crate::model::InternalAddress, crate::model::PhysicalRange),
        write: bool,
        mode: M::Mode,
    ) -> Result<usize, crate::memory::mmu::table::TableError<M::Error>> {
        usage.user_words::<N>(address, owned, write, true, mode)
    }

    unsafe fn read_initial<const N: usize>(address: usize) -> Option<[u64; N]> {
        super::user::words::copy_profile()
            .then(|| unsafe { super::user::words::load_words(address) })
    }

    unsafe fn write_initial(address: usize, words: &[u64]) -> bool {
        if !super::user::words::copy_profile() {
            return false;
        }
        unsafe { super::user::words::store_words(address, words) };
        true
    }

    fn accepts_word(address: u64) -> bool {
        address != 0 && address < 1 << 38 && address.is_multiple_of(8)
    }

    unsafe fn copy_word(
        context: crate::memory::mmu::treaty::Context,
        address: u64,
        write: Option<u64>,
    ) -> Option<u64> {
        unsafe { super::user::words::copy_view_word(context, address, write) }
    }
}
