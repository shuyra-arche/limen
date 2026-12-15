//! Trusted local execution and fixed Executor storage.

use crate::processor::treaty::local::LocalAddress;
use crate::processor::treaty::{ProcessorId, entry::EntryControl, local::LocalRegisters};
use core::cell::OnceCell;
use core::marker::PhantomData;
use core::ptr;
use core::{cell::Cell, ops::Range};

use crate::processor::execution::runtime::RuntimeTrap;
use core::any::Any;

use super::LocalSupply;
use crate::processor::Idle;
use crate::processor::{LocalProtection, Masking, ProtectionSource};

#[cfg(limen_handoff = "sbi")]
mod boot;
#[cfg(limen_handoff = "sbi")]
pub use boot::BootEntry;
mod protection;

use super::super::{backend::entry as machine, registers::ResidentRegisters};

pub(crate) fn stack_pointer() -> usize {
    ResidentRegisters::stack_pointer()
}
pub use protection::Protection;

type Resident = <ResidentRegisters as LocalAddress>::Storage;
type Controls = <machine::Native as EntryControl>::Controls;

/// Verified native entry and the independent terminal stack exclusion.
#[derive(Clone, Copy)]
pub(crate) struct Entry {
    native: Controls,
    start: usize,
    end: usize,
}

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

#[derive(Clone, Copy)]
struct DispatcherBinding {
    scope: usize,
    slot: usize,
}

/// Qualification for the installed boot processor's ordinary entry.
/// The trusted handoff delivers it once. Its consumer must still verify
/// the current executor before establishing the dispatcher.
#[must_use]
pub struct InitialEntry {
    local: &'static Executor,
    processor_local: PhantomData<*mut ()>,
}

impl InitialEntry {
    pub fn is_current(&self) -> bool {
        ordinary_local().is_some_and(|local| ptr::eq(local, self.local))
    }
}

/// Resident storage supplied by one actual CPU's construction path.
pub struct ProcessorLocalStorage<S: LocalSupply, M: Masking> {
    resident: Resident,
    participant: S,
    protection: LocalProtection<M>,
}

// Only the entering CPU binds or accesses the local records. Queue successors
// access individual published nodes through Sync's atomic links.
unsafe impl<S: LocalSupply, M: Masking> Sync for ProcessorLocalStorage<S, M> {}

impl<S: LocalSupply, M: Masking> ProcessorLocalStorage<S, M> {
    pub const fn new(participant: S) -> Self {
        Self {
            resident: Resident::new(),
            participant,
            protection: LocalProtection::new(),
        }
    }

    /// Bind the Image's matching hardware wait to this local protection state.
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
pub(crate) struct Material {
    resident: &'static Resident,
    participant: &'static dyn LocalSupply,
    protection: ProtectionSource<'static>,
}

// The image can publish a stable material record. Only its designated entering
// CPU binds the processor-local protection state and the participant supply.
unsafe impl Sync for Material {}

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
        unsafe { ResidentRegisters::install(resident) };
        local
    }
}

struct BoundMaterial {
    participant: &'static dyn Any,
    protection: ProtectionSource<'static>,
}

pub const PANIC_OFFSET: usize =
    core::mem::offset_of!(Resident, executor) + core::mem::offset_of!(Executor, panic_top);

/// Fixed storage belonging to the verified physical CPU that took this entry.
#[repr(C)]
pub(crate) struct Executor {
    panic_top: core::sync::atomic::AtomicUsize,
    identity: Cell<ProcessorId>,
    entry: Cell<Option<Entry>>,
    dispatcher: Cell<Option<DispatcherBinding>>,
    runtime: Cell<Option<&'static RuntimeTrap>>,
    material: OnceCell<BoundMaterial>,
}

// The boot path installs this address only on the owning CPU. The only access
// from other CPUs is through the atomics in fixed queue nodes.
unsafe impl Sync for Executor {}

impl Executor {
    pub(crate) const fn new() -> Self {
        Self {
            identity: Cell::new(ProcessorId::new(0)),
            panic_top: core::sync::atomic::AtomicUsize::new(0),
            entry: Cell::new(None),
            dispatcher: Cell::new(None),
            runtime: Cell::new(None),
            material: OnceCell::new(),
        }
    }

    #[cfg(target_arch = "x86_64")]
    pub(in crate::processor) fn panic_word(&self) -> usize {
        self.panic_top.as_ptr().expose_provenance()
    }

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

    pub(in crate::processor) fn protection(&self) -> ProtectionSource<'static> {
        self.material
            .get()
            .expect("bound local material")
            .protection
    }

    pub(in crate::processor) fn identity(&self) -> ProcessorId {
        self.identity.get()
    }

    pub(in crate::processor) fn runtime(&self) -> Option<&'static RuntimeTrap> {
        self.runtime.get()
    }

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
    pub(crate) unsafe fn initial_entry(&'static self) -> InitialEntry {
        assert!(ordinary_local().is_some_and(|local| ptr::eq(local, self)));
        InitialEntry {
            local: self,
            processor_local: PhantomData,
        }
    }
}

fn installed() -> Option<&'static Resident> {
    // The trusted machine entry clears the local register before any ordinary
    // Rust call. Until another trusted entry takes over, it is either zero or
    // the exact installed permanent local address. This is not a mechanism
    // for interpreting an arbitrary inherited or user-controlled register.
    unsafe { ptr::with_exposed_provenance::<Resident>(ResidentRegisters::address()).as_ref() }
}

/// The native resident storage is accessible only at the verified ordinary
/// entry. Its ISA-specific resources remain with their actual owners.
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
pub(in crate::processor) fn ordinary_local() -> Option<&'static Executor> {
    Some(&ordinary_storage()?.executor)
}

/// Called from the recovering IRQ vector after saving the interrupted frame.
pub(in crate::processor) fn interrupt_local() -> Option<(ProcessorId, &'static RuntimeTrap)> {
    let (local, runtime) = interrupt_executor()?;
    Some((local.identity(), runtime))
}

fn interrupt_executor() -> Option<(&'static Executor, &'static RuntimeTrap)> {
    let observed = machine::Native::observe()?;
    let local = &installed()?.executor;
    let runtime = local.runtime()?;
    (runtime.interrupt_context(observed) && runtime.stack().contains(&stack_pointer()))
        .then_some((local, runtime))
}

pub(crate) fn dispatcher_bound() -> bool {
    ordinary_local().is_some_and(|local| local.dispatcher.get().is_some())
}

/// Processor-local discovery of the permanently associated machine record.
pub(crate) fn dispatcher_slot(scope: usize) -> Option<(ProcessorId, usize)> {
    let local = ordinary_local()?;
    let binding = local.dispatcher.get()?;
    (binding.scope == scope).then_some((local.identity(), binding.slot))
}

pub(in crate::processor) fn interrupt_dispatcher_slot(
    scope: usize,
    processor: ProcessorId,
) -> Option<usize> {
    let (local, _) = interrupt_executor()?;
    let binding = local.dispatcher.get()?;
    (binding.scope == scope
        && local.identity() == processor
        && local.protection().depth().is_none())
    .then_some(binding.slot)
}

/// The caller has reserved a unique machine record for this Executor. The record
/// remains stable and no ordinary entry may interleave this publication.
pub(crate) unsafe fn bind_dispatcher(scope: usize, slot: usize) {
    let local = ordinary_local().expect("verified ordinary processor");
    assert!(local.dispatcher.get().is_none());
    local
        .dispatcher
        .set(Some(DispatcherBinding { scope, slot }));
}
