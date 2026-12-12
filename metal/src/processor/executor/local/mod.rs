//! Trusted local execution and fixed Executor storage.

#[cfg(limen_target)]
use crate::processor::treaty::local::LocalAddress;
#[cfg(limen_target)]
use crate::processor::treaty::{ProcessorId, entry::EntryControl, local::LocalRegisters};
use core::cell::OnceCell;
#[cfg(limen_target)]
use core::marker::PhantomData;
#[cfg(limen_target)]
use core::ptr;
#[cfg(limen_target)]
use core::{cell::Cell, ops::Range};

#[cfg(limen_target)]
use super::super::execution::runtime::RuntimeTrap;
use core::any::Any;

/// Consumer storage installed once with the trusted local machine record.
///
/// # Safety
/// Storage may be shared by address for startup. Only its designated CPU
/// may bind it or access the resulting processor-local record. Implementors
/// must retain its actual storage and identity for the whole installation.
pub unsafe trait LocalSupply: 'static {
    /// # Safety
    /// Called once by the entering CPU, before publication of the local address.
    unsafe fn bind(&'static self) -> &'static dyn Any;
}
#[cfg(limen_target)]
use crate::processor::Idle;
#[cfg(limen_target)]
use crate::processor::{LocalProtection, Masking, ProtectionSource};

#[cfg(limen_handoff = "sbi")]
mod boot;
#[cfg(limen_handoff = "sbi")]
pub use boot::BootEntry;
mod protection;
#[cfg(limen_target)]
pub(crate) mod stack;

#[cfg(limen_target)]
use super::backend::{entry as machine, local as native};

#[cfg(limen_target)]
pub(crate) fn stack_pointer() -> usize {
    native::Native::stack_pointer()
}
pub use protection::Protection;

#[cfg(limen_target)]
type Resident = <native::Native as LocalAddress>::Storage;
#[cfg(limen_target)]
type Controls = <machine::Native as EntryControl>::Controls;

/// Verified native entry and the independent terminal stack exclusion.
#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    native: Controls,
    start: usize,
    end: usize,
}

#[cfg(limen_target)]
impl Entry {
    /// Check actual installed controls against the entry owner's expected
    /// representation. The caller still owns all vector/stack lifetimes.
    pub(in crate::processor::executor) fn admit(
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
    pub fn is_current(&self) -> bool {
        ordinary_local().is_some_and(|local| ptr::eq(local, self.local))
    }
}

/// Resident storage supplied by one actual CPU's construction path.
#[cfg(limen_target)]
pub struct ProcessorLocalStorage<S: LocalSupply, M: Masking> {
    resident: Resident,
    participant: S,
    protection: LocalProtection<M>,
}

// Only the entering CPU binds or accesses the local records. Queue successors
// access individual published nodes through Sync's atomic links.
#[cfg(limen_target)]
unsafe impl<S: LocalSupply, M: Masking> Sync for ProcessorLocalStorage<S, M> {}

#[cfg(limen_target)]
impl<S: LocalSupply, M: Masking> ProcessorLocalStorage<S, M> {
    pub const fn new(participant: S) -> Self {
        Self {
            resident: Resident::new(),
            participant,
            protection: LocalProtection::new(),
        }
    }

    /// Bind the Image's matching hardware wait to this local protection state.
    #[cfg(limen_target)]
    pub const fn with_idle(participant: S) -> Self
    where
        M: Idle,
    {
        Self {
            protection: LocalProtection::with_idle(),
            resident: Resident::new(),
            participant,
        }
    }

    pub(crate) const fn material(&'static self) -> Material {
        Material {
            resident: &self.resident,
            participant: &self.participant,
            protection: self.protection.source(),
        }
    }
}

/// Fixed local material passed from the construction site to native startup.
#[cfg(limen_target)]
pub(crate) struct Material {
    resident: &'static Resident,
    participant: &'static dyn LocalSupply,
    protection: ProtectionSource<'static>,
}

// The image can publish a stable material record. Only its designated entering
// CPU binds the processor-local protection state and the participant supply.
#[cfg(limen_target)]
unsafe impl Sync for Material {}

#[cfg(limen_target)]
impl Material {
    /// # Safety
    /// Only the entering CPU may establish the fixed participant
    /// association, before installing any local register or ordinary operation.
    unsafe fn bind(&self) -> &'static Resident {
        let bound = BoundMaterial {
            participant: unsafe { self.participant.bind() },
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
    pub(in crate::processor::executor) unsafe fn install(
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
    participant: &'static dyn Any,
    #[cfg(limen_target)]
    protection: ProtectionSource<'static>,
}

#[cfg(limen_target)]
pub const PANIC_OFFSET: usize =
    core::mem::offset_of!(Resident, executor) + core::mem::offset_of!(Executor, panic_top);

/// Fixed storage belonging to the verified physical CPU that took this entry.
#[repr(C)]
pub(crate) struct Executor {
    #[cfg(limen_target)]
    panic_top: core::sync::atomic::AtomicUsize,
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
    #[cfg(limen_target)]
    pub(crate) const fn new() -> Self {
        Self {
            #[cfg(limen_target)]
            identity: Cell::new(ProcessorId::new(0)),
            panic_top: core::sync::atomic::AtomicUsize::new(0),
            #[cfg(limen_target)]
            entry: Cell::new(None),
            #[cfg(limen_target)]
            cooperative: Cell::new(None),
            #[cfg(limen_target)]
            runtime: Cell::new(None),
            material: OnceCell::new(),
        }
    }

    #[cfg(limen_target)]
    #[cfg(target_arch = "x86_64")]
    pub(in crate::processor) fn panic_word(&self) -> usize {
        self.panic_top.as_ptr().expose_provenance()
    }

    #[cfg(limen_target)]
    pub(in crate::processor) fn arm_panic(&self, top: usize) {
        // The dispatcher can bind exactly once. Never reset a claimed stack.
        self.panic_top
            .compare_exchange(
                0,
                top,
                core::sync::atomic::Ordering::Release,
                core::sync::atomic::Ordering::Relaxed,
            )
            .expect("first dispatcher");
    }

    #[cfg(limen_target)]
    pub(in crate::processor) fn protection(&self) -> ProtectionSource<'static> {
        self.material
            .get()
            .expect("bound local material")
            .protection
    }

    #[cfg(limen_target)]
    pub(in crate::processor) fn identity(&self) -> ProcessorId {
        self.identity.get()
    }

    #[cfg(limen_target)]
    pub(in crate::processor) fn runtime(&self) -> Option<&'static RuntimeTrap> {
        self.runtime.get()
    }

    #[cfg(limen_target)]
    pub(in crate::processor) fn publish_runtime(&self, runtime: &'static RuntimeTrap) {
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
    pub(crate) unsafe fn major(&'static self) -> Major {
        assert!(ordinary_local().is_some_and(|local| ptr::eq(local, self)));
        Major {
            local: self,
            processor_local: PhantomData,
        }
    }
}

#[cfg(limen_target)]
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
pub(in crate::processor::executor) fn ordinary_storage() -> Option<&'static Resident> {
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
pub(in crate::processor) fn ordinary_local() -> Option<&'static Executor> {
    Some(&ordinary_storage()?.executor)
}

/// Called from the recovering IRQ vector after saving the interrupted frame.
#[cfg(limen_target)]
pub(in crate::processor) fn interrupt_local() -> Option<(ProcessorId, &'static RuntimeTrap)> {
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

#[cfg(limen_target)]
pub(crate) fn cooperative_bound() -> bool {
    ordinary_local().is_some_and(|local| local.cooperative.get().is_some())
}

/// Processor-local discovery of the permanently associated machine record.
#[cfg(limen_target)]
pub(crate) fn cooperative_slot(scope: usize) -> Option<(ProcessorId, usize)> {
    let local = ordinary_local()?;
    let binding = local.cooperative.get()?;
    (binding.scope == scope).then_some((local.identity(), binding.slot))
}

#[cfg(limen_target)]
pub(in crate::processor) fn interrupt_cooperative_slot(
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
pub(crate) unsafe fn bind_cooperative(scope: usize, slot: usize) {
    let local = ordinary_local().expect("verified ordinary processor");
    assert!(local.cooperative.get().is_none());
    local
        .cooperative
        .set(Some(CooperativeBinding { scope, slot }));
}
