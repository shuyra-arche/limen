//! Typed local translation binding. The ABI fixes the value shapes only.
//! The image supplies all transition rules and native effects together.
//! A Domain is a description. Only LocalContext owns the active installation.
use super::{InternalFormat, native_installation::NativeInstallation};
use crate::{
    memory::mmu::{
        native::{Maintenance, MaintenanceSet},
        treaty::SwitchError,
    },
    model::{InternalAddress, PhysicalAddress},
};
use core::ptr::NonNull;

#[cfg(target_arch = "aarch64")]
pub use super::aarch64::installation::{Admission, Controls, Predecessor, Preparation, Profile};
#[cfg(target_arch = "riscv64")]
pub use super::riscv64::installation::{Admission, Controls, Predecessor, Preparation, Profile};
#[cfg(target_arch = "x86_64")]
pub use super::x86_64::installation::{Admission, Controls, Predecessor, Preparation, Profile};

pub struct Domain {
    pub format: Profile,
    pub boot: Option<Predecessor>,
}

/// Native decisions and writes for a single installed profile.
///
/// # Safety
/// Bind the exact executing CPU, control snapshot and retained predecessor.
/// Validate every transition against that domain. Observe actual registers
/// even after an unexpected effect. Keep unrelated controls unchanged and
/// complete all architecturally required local ordering before return.
pub unsafe trait LocalTranslation: Maintenance {
    /// # Safety
    /// The caller holds the original register, mapping and continuity scope
    /// for this admission, including any borrowed boot path.
    unsafe fn admit(
        processor: usize,
        request: Admission,
    ) -> Result<(Domain, Controls), SwitchError>;
    fn check(processor: usize) -> Result<(), SwitchError>;
    /// # Safety
    /// Executing in the original privileged translation scope.
    unsafe fn observe() -> Result<Controls, SwitchError>;
    fn physical_root(scope: &Domain, controls: Controls) -> Option<PhysicalAddress>;
    fn supports(scope: &Domain, previous: Controls, requested: Controls) -> bool;
    fn prepare(scope: &Domain, previous: Controls, input: Preparation) -> Option<Controls>;
    fn prepare_table(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls>;
    fn prepare_successor(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        Self::prepare_table(scope, previous, table, root)
    }
    fn prepare_peer(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        Self::prepare_successor(scope, previous, table, root)
    }
    fn supports_owned_lower(_: &Domain, _: Controls, _: Controls) -> bool {
        false
    }
    fn boot_predecessor(_: &Domain) -> Option<Controls> {
        None
    }
    fn release_boot(_: &mut Domain) -> Option<Controls> {
        None
    }
    fn local_flags(_: Controls) -> u8 {
        0
    }
    fn with_local_flags(controls: Controls, _: u8) -> Controls {
        controls
    }
    /// # Safety
    /// The caller retains the original page and identity mapping. Check
    /// the slot and root before reading any descriptor from it.
    unsafe fn original_branch(
        _: &Domain,
        _: Controls,
        _: InternalFormat,
        _: NonNull<u64>,
        _: usize,
    ) -> Result<u64, SwitchError> {
        Err(SwitchError::Scope)
    }
    /// # Safety
    /// Both admitted trees, any transfer path and the pending record are
    /// retained through the subsequent independent readback.
    unsafe fn install(scope: &Domain, next: Controls);
}

type PrepareTable = fn(&Domain, Controls, InternalFormat, PhysicalAddress) -> Option<Controls>;
type ReadBranch =
    unsafe fn(&Domain, Controls, InternalFormat, NonNull<u64>, usize) -> Result<u64, SwitchError>;

/// Constructed once by the image. No runtime provider replacement is possible.
pub struct InstallationSet {
    maintenance: MaintenanceSet,
    admit: unsafe fn(usize, Admission) -> Result<(Domain, Controls), SwitchError>,
    check: fn(usize) -> Result<(), SwitchError>,
    observe: unsafe fn() -> Result<Controls, SwitchError>,
    physical_root: fn(&Domain, Controls) -> Option<PhysicalAddress>,
    supports: fn(&Domain, Controls, Controls) -> bool,
    prepare: fn(&Domain, Controls, Preparation) -> Option<Controls>,
    prepare_table: PrepareTable,
    prepare_successor: PrepareTable,
    prepare_peer: PrepareTable,
    supports_owned_lower: fn(&Domain, Controls, Controls) -> bool,
    boot_predecessor: fn(&Domain) -> Option<Controls>,
    release_boot: fn(&mut Domain) -> Option<Controls>,
    local_flags: fn(Controls) -> u8,
    with_local_flags: fn(Controls, u8) -> Controls,
    original_branch: ReadBranch,
    install: unsafe fn(&Domain, Controls),
}
impl InstallationSet {
    pub const fn new<T: LocalTranslation>() -> Self {
        Self {
            maintenance: MaintenanceSet::new::<T>(),
            admit: T::admit,
            check: T::check,
            observe: T::observe,
            physical_root: T::physical_root,
            supports: T::supports,
            prepare: T::prepare,
            prepare_table: T::prepare_table,
            prepare_successor: T::prepare_successor,
            prepare_peer: T::prepare_peer,
            supports_owned_lower: T::supports_owned_lower,
            boot_predecessor: T::boot_predecessor,
            release_boot: T::release_boot,
            local_flags: T::local_flags,
            with_local_flags: T::with_local_flags,
            original_branch: T::original_branch,
            install: T::install,
        }
    }
}

unsafe extern "Rust" {
    safe static LIMEN_LOCAL_TRANSLATION: InstallationSet;
}

impl Domain {
    // Only the typed admission adapter may convert a request into a LocalContext.
    pub(super) unsafe fn admit<'s>(
        processor: usize,
        request: Admission,
    ) -> Result<(super::installation::LocalContext<'s>, Profile), SwitchError> {
        let (domain, initial) = unsafe { (LIMEN_LOCAL_TRANSLATION.admit)(processor, request) }?;
        let profile = domain.format;
        Ok((
            super::installation::LocalContext::bind(processor, domain, initial),
            profile,
        ))
    }
}
unsafe impl NativeInstallation for Domain {
    type Controls = Controls;
    type Profile = Profile;
    type Preparation = Preparation;
    fn profile(&self) -> Profile {
        self.format
    }
    fn check(processor: usize) -> Result<(), SwitchError> {
        (LIMEN_LOCAL_TRANSLATION.check)(processor)
    }
    unsafe fn observe() -> Result<Controls, SwitchError> {
        unsafe { (LIMEN_LOCAL_TRANSLATION.observe)() }
    }
    fn physical_root(&self, c: Controls) -> Option<PhysicalAddress> {
        (LIMEN_LOCAL_TRANSLATION.physical_root)(self, c)
    }
    fn supports(&self, previous: Controls, next: Controls) -> bool {
        (LIMEN_LOCAL_TRANSLATION.supports)(self, previous, next)
    }
    fn prepare(&self, previous: Controls, input: Preparation) -> Option<Controls> {
        (LIMEN_LOCAL_TRANSLATION.prepare)(self, previous, input)
    }
    fn prepare_table(
        &self,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        (LIMEN_LOCAL_TRANSLATION.prepare_table)(self, previous, table, root)
    }
    fn prepare_successor(
        &self,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        (LIMEN_LOCAL_TRANSLATION.prepare_successor)(self, previous, table, root)
    }
    fn prepare_peer(
        &self,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        (LIMEN_LOCAL_TRANSLATION.prepare_peer)(self, previous, table, root)
    }
    fn supports_owned_lower(&self, previous: Controls, next: Controls) -> bool {
        (LIMEN_LOCAL_TRANSLATION.supports_owned_lower)(self, previous, next)
    }
    fn boot_predecessor(&self) -> Option<Controls> {
        (LIMEN_LOCAL_TRANSLATION.boot_predecessor)(self)
    }
    fn release_boot(&mut self) -> Option<Controls> {
        (LIMEN_LOCAL_TRANSLATION.release_boot)(self)
    }
    fn local_flags(c: Controls) -> u8 {
        (LIMEN_LOCAL_TRANSLATION.local_flags)(c)
    }
    fn with_local_flags(c: Controls, f: u8) -> Controls {
        (LIMEN_LOCAL_TRANSLATION.with_local_flags)(c, f)
    }
    unsafe fn original_branch(
        &self,
        previous: Controls,
        table: InternalFormat,
        page: NonNull<u64>,
        index: usize,
    ) -> Result<u64, SwitchError> {
        unsafe { (LIMEN_LOCAL_TRANSLATION.original_branch)(self, previous, table, page, index) }
    }
    unsafe fn install(&self, next: Controls) {
        unsafe { (LIMEN_LOCAL_TRANSLATION.install)(self, next) }
    }
    unsafe fn order_table(&self) {
        unsafe { LIMEN_LOCAL_TRANSLATION.maintenance.order_table() }
    }
    unsafe fn synchronize_tree(&self) {
        unsafe { LIMEN_LOCAL_TRANSLATION.maintenance.synchronize_tree() }
    }
    unsafe fn synchronize_instructions(&self) {
        unsafe {
            LIMEN_LOCAL_TRANSLATION
                .maintenance
                .synchronize_instructions()
        }
    }
    unsafe fn synchronize_leaf(&self, address: InternalAddress) {
        unsafe {
            LIMEN_LOCAL_TRANSLATION
                .maintenance
                .synchronize_leaf(address.get())
        }
    }
}
