//! Trusted local execution and fixed Executor storage.

#[cfg(any(limen_target, test))]
use crate::metal::processor::treaty::local::LocalAddress;
#[cfg(limen_target)]
use crate::metal::processor::treaty::{ProcessorId, entry::EntryControl, local::LocalRegisters};
use core::cell::OnceCell;
#[cfg(limen_target)]
use core::marker::PhantomData;
#[cfg(any(limen_target, test))]
use core::ptr;
#[cfg(limen_target)]
use core::{cell::Cell, ops::Range};

#[cfg(limen_target)]
use super::super::execution::runtime::RuntimeTrap;
use crate::metal::sync::local::LocalSync;
#[cfg(any(limen_target, test))]
use crate::metal::sync::local::{self as synchronization, Supply};
#[cfg(any(limen_target, test))]
use metal::processor::{LocalProtection, Masking, ProtectionSource};
#[cfg(limen_target)]
use metal::processor::Idle;

#[cfg(limen_handoff = "sbi")]
mod boot;
#[cfg(limen_handoff = "sbi")]
pub use boot::BootEntry;
mod protection;
#[cfg(limen_target)]
pub(in crate::metal) mod stack;

#[cfg(limen_target)]
use super::backend::{entry as machine, local as native};

#[cfg(limen_target)]
pub(in crate::metal) fn stack_pointer() -> usize {
    native::Native::stack_pointer()
}
pub(in crate::metal) use protection::Protection;

#[cfg(all(test, not(limen_target)))]
#[path = "../../../../../tests/metal/processor/executor/mod.rs"]
mod native;
#[cfg(all(test, not(limen_target)))]
pub(crate) use native::supply;
#[cfg(any(limen_target, test))]
type Resident = <native::Native as LocalAddress>::Storage;
#[cfg(limen_target)]
type Controls = <machine::Native as EntryControl>::Controls;

/// Verified native entry and the independent terminal stack exclusion.
#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub(in crate::metal) struct Entry {
    native: Controls,
    start: usize,
    end: usize,
}

#[cfg(limen_target)]
impl Entry {
    /// Check actual installed controls against the entry owner's expected
    /// representation. The caller still owns all vector/stack lifetimes.
    pub(in crate::metal::processor::executor) fn admit(
        expected: Controls,
        terminal: Range<usize>,
    ) -> Option<Self> {
        if terminal.is_empty() || machine::Native::observe() != Some(expected) {
            return None;
        }
        let entry = Self {
            native: expected,
            start: terminal.start,
            end: terminal.end,
        };
        entry.permits(expected).then_some(entry)
    }

    fn permits(self, observed: Controls) -> bool {
        self.native == observed && !(self.start..self.end).contains(&stack_pointer())
    }
}

#[cfg(limen_target)]
#[derive(Clone, Copy)]
struct CooperativeBinding {
    scope: usize,
    slot: usize,
}

/// The permanent local state installed by the native major entry.
///
/// Startup can move this hardware relation to the cooperative constructor
/// once. Its use must still match the actual processor and ordinary entry.
#[cfg(limen_target)]
#[must_use]
pub struct Major {
    local: &'static Executor,
    processor_local: PhantomData<*mut ()>,
}

#[cfg(limen_target)]
impl Major {
    pub(crate) fn is_current(&self) -> bool {
        ordinary_local().is_some_and(|local| ptr::eq(local, self.local))
    }
}

/// Resident storage supplied by one actual CPU's construction path.
#[cfg(any(limen_target, test))]
pub struct ProcessorLocalStorage<const N: usize, M: Masking> {
    resident: Resident,
    synchronization: Supply<N>,
    protection: LocalProtection<M>,
}

// Only the entering CPU binds or accesses the local records. Queue successors
// access individual published nodes through Sync's atomic links.
#[cfg(any(limen_target, test))]
unsafe impl<const N: usize, M: Masking> Sync for ProcessorLocalStorage<N, M> {}

#[cfg(any(limen_target, test))]
impl<const N: usize, M: Masking> ProcessorLocalStorage<N, M> {
    pub const fn new(synchronization: Supply<N>) -> Self {
        Self {
            resident: Resident::new(),
            synchronization,
            protection: LocalProtection::new(),
        }
    }

    /// Bind the Image's matching hardware wait to this local protection state.
    #[cfg(limen_target)]
    pub const fn with_idle(synchronization: Supply<N>) -> Self
    where
        M: Idle,
    {
        Self {
            protection: LocalProtection::with_idle(),
            ..Self::new(synchronization)
        }
    }

    pub(in crate::metal) const fn material(&'static self) -> Material {
        Material {
            resident: &self.resident,
            synchronization: self.synchronization.material(),
            protection: self.protection.source(),
        }
    }
}

#[cfg(all(test, not(limen_target)))]
type LocalStorage<const N: usize> = ProcessorLocalStorage<N, native::Native>;

/// Fixed local material passed from the construction site to native startup.
#[cfg(any(limen_target, test))]
pub(in crate::metal) struct Material {
    resident: &'static Resident,
    synchronization: synchronization::Material,
    protection: ProtectionSource<'static>,
}

// The image can publish a stable material record. Only its designated entering
// CPU binds the processor-local protection state and the synchronization supply.
#[cfg(any(limen_target, test))]
unsafe impl Sync for Material {}

#[cfg(any(limen_target, test))]
impl Material {
    /// # Safety
    /// Only the entering CPU may establish the fixed synchronization
    /// association, before installing any local register or ordinary operation.
    unsafe fn bind(&self) -> &'static Resident {
        let bound = BoundMaterial {
            synchronization: unsafe { self.synchronization.bind() },
            protection: self.protection,
        };
        assert!(self.resident.executor.material.set(bound).is_ok());
        self.resident
    }

    /// Install the original resident native storage, including the shared
    /// Executor, on the entering CPU. Its fixed material must be exclusive.
    ///
    /// # Safety
    /// The actual entry owner retains the vectors, terminal and ordinary
    /// stacks. No ordinary interrupt or continuation may enter during install.
    #[cfg(limen_target)]
    pub(in crate::metal::processor::executor) unsafe fn install(
        &self,
        identity: usize,
        entry: Entry,
    ) -> &'static Executor {
        let resident = unsafe { self.bind() };
        let local = &resident.executor;
        assert!(machine::Native::observe().is_some_and(|observed| entry.permits(observed)));
        assert!(local.entry.get().is_none());
        local.entry.set(Some(entry));
        local.identity.set(ProcessorId::new(identity));
        unsafe { native::Native::install(resident) };
        local
    }
}

struct BoundMaterial {
    synchronization: &'static LocalSync,
    #[cfg(any(limen_target, test))]
    protection: ProtectionSource<'static>,
}

/// Fixed storage belonging to the verified physical CPU that took this entry.
pub(in crate::metal) struct Executor {
    #[cfg(limen_target)]
    identity: Cell<ProcessorId>,
    #[cfg(limen_target)]
    entry: Cell<Option<Entry>>,
    #[cfg(limen_target)]
    cooperative: Cell<Option<CooperativeBinding>>,
    #[cfg(limen_target)]
    runtime: Cell<Option<&'static RuntimeTrap>>,
    material: OnceCell<BoundMaterial>,
}

// The boot path installs this address only on the owning CPU. The only access
// from other CPUs is through the atomics in fixed queue nodes.
unsafe impl Sync for Executor {}

impl Executor {
    #[cfg(any(limen_target, test))]
    pub(in crate::metal) const fn new() -> Self {
        Self {
            #[cfg(limen_target)]
            identity: Cell::new(ProcessorId::new(0)),
            #[cfg(limen_target)]
            entry: Cell::new(None),
            #[cfg(limen_target)]
            cooperative: Cell::new(None),
            #[cfg(limen_target)]
            runtime: Cell::new(None),
            material: OnceCell::new(),
        }
    }

    #[cfg(any(limen_target, test))]
    pub(in crate::metal::processor) fn protection(&self) -> ProtectionSource<'static> {
        self.material
            .get()
            .expect("bound local material")
            .protection
    }

    #[cfg(limen_target)]
    pub(in crate::metal::processor) fn identity(&self) -> ProcessorId {
        self.identity.get()
    }

    #[cfg(limen_target)]
    pub(in crate::metal::processor) fn runtime(&self) -> Option<&'static RuntimeTrap> {
        self.runtime.get()
    }

    #[cfg(limen_target)]
    pub(in crate::metal::processor) fn publish_runtime(&self, runtime: &'static RuntimeTrap) {
        let entry = self.entry.get().expect("admitted local entry");
        self.runtime.set(Some(runtime));
        self.entry.set(Some(Entry {
            native: runtime.ordinary_entry(),
            ..entry
        }));
    }

    /// # Safety
    /// Only the trusted native major entry may deliver this relation, once,
    /// from its own installed permanent local state and ordinary entry.
    #[cfg(limen_target)]
    pub(in crate::metal) unsafe fn major(&'static self) -> Major {
        assert!(ordinary_local().is_some_and(|local| ptr::eq(local, self)));
        Major {
            local: self,
            processor_local: PhantomData,
        }
    }
}

#[cfg(any(limen_target, test))]
fn installed() -> Option<&'static Resident> {
    // The trusted machine entry clears the local register before any ordinary
    // Rust call. Until another trusted entry takes over, it is either zero or
    // the exact installed permanent local address. This is not a mechanism
    // for interpreting an arbitrary inherited or user-controlled register.
    unsafe { ptr::with_exposed_provenance::<Resident>(native::Native::address()).as_ref() }
}

/// The native resident storage is accessible only at the verified ordinary
/// entry. Its ISA-specific resources remain with their actual owners.
#[cfg(limen_target)]
pub(in crate::metal::processor::executor) fn ordinary_storage() -> Option<&'static Resident> {
    let observed = machine::Native::observe()?;
    let resident = installed()?;
    let local = &resident.executor;
    if local
        .runtime()
        .is_some_and(|runtime| !runtime.ordinary_context())
    {
        return None;
    }
    local.entry.get()?.permits(observed).then_some(resident)
}

/// Only a trusted current kernel entry can acquire ordinary local protection.
#[cfg(limen_target)]
pub(in crate::metal::processor) fn ordinary_local() -> Option<&'static Executor> {
    Some(&ordinary_storage()?.executor)
}

/// Called from the recovering IRQ vector after saving the interrupted frame.
#[cfg(limen_target)]
pub(in crate::metal::processor) fn interrupt_local() -> Option<(ProcessorId, &'static RuntimeTrap)>
{
    let (local, runtime) = interrupt_executor()?;
    Some((local.identity(), runtime))
}

#[cfg(limen_target)]
fn interrupt_executor() -> Option<(&'static Executor, &'static RuntimeTrap)> {
    let observed = machine::Native::observe()?;
    let local = &installed()?.executor;
    let runtime = local.runtime()?;
    (runtime.interrupt_context(observed) && runtime.stack().contains(&stack_pointer()))
        .then_some((local, runtime))
}

#[cfg(all(test, not(limen_target)))]
pub(in crate::metal::processor) fn ordinary_local() -> Option<&'static Executor> {
    Some(&installed()?.executor)
}

#[cfg(limen_target)]
pub(in crate::metal) fn cooperative_bound() -> bool {
    ordinary_local().is_some_and(|local| local.cooperative.get().is_some())
}

/// Processor-local discovery of the permanently associated machine record.
#[cfg(limen_target)]
pub(in crate::metal) fn cooperative_slot(scope: usize) -> Option<(ProcessorId, usize)> {
    let local = ordinary_local()?;
    let binding = local.cooperative.get()?;
    (binding.scope == scope).then_some((local.identity(), binding.slot))
}

#[cfg(limen_target)]
pub(in crate::metal::processor) fn interrupt_cooperative_slot(
    scope: usize,
    processor: ProcessorId,
) -> Option<usize> {
    let (local, _) = interrupt_executor()?;
    let binding = local.cooperative.get()?;
    (binding.scope == scope
        && local.identity() == processor
        && local.protection().depth().is_none())
    .then_some(binding.slot)
}

/// The caller has reserved a unique machine record for this Executor. The record
/// remains stable and no ordinary entry may interleave this publication.
#[cfg(limen_target)]
pub(in crate::metal) unsafe fn bind_cooperative(scope: usize, slot: usize) {
    let local = ordinary_local().expect("verified ordinary processor");
    assert!(local.cooperative.get().is_none());
    local
        .cooperative
        .set(Some(CooperativeBinding { scope, slot }));
}
