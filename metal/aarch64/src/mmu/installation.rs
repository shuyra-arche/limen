//! Local installation and predecessor rules for this translation provider.
use super::Translation;
use core::ptr::NonNull;
use metal::memory::mmu::{
    arm::{El1Registers, LowerPath},
    internal::aarch64::{
        context::Controls,
        format::{Format, Root},
        installation::Predecessor as Boot,
    },
};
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

trait Roots {
    fn root(&self, controls: Controls) -> PhysicalAddress;
    fn with_root(&self, controls: Controls, root: PhysicalAddress) -> Option<Controls>;
    fn prepare_owned_lower(
        &self,
        current: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls>;
}
impl Roots for Domain {
    fn root(&self, controls: Controls) -> PhysicalAddress {
        Translation::root(self.format.root(), controls)
    }

    fn with_root(&self, controls: Controls, root: PhysicalAddress) -> Option<Controls> {
        let (prior, enabled) = match &self.boot {
            Some(
                Boot::InactiveUpper { original, enabled }
                | Boot::Lower {
                    original, enabled, ..
                },
            ) => (*original, Some(*enabled)),
            _ => (controls, None),
        };
        Translation::with_root(self.format, prior, root, enabled)
    }

    // This is distinct from the two directions admitted by Boot::Lower.
    // It uses its retained high path but never selects its predecessor.
    fn prepare_owned_lower(
        &self,
        current: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        if table.profile() != Some(self.format) {
            return None;
        }
        let next = self.with_root(current, root)?;
        Translation::supports_owned_lower(self, current, next).then_some(next)
    }
}

unsafe fn local_format(controls: Controls, root: Root) -> Option<Format> {
    let features = unsafe { Translation::features() };
    Translation::qualify(controls, root, features)
}
unsafe fn admit_root(processor: usize, selected: Root) -> Result<(Domain, Controls), SwitchError> {
    Translation::check(processor)?;
    let initial = unsafe { Controls::current() };
    let format = unsafe { local_format(initial, selected) }.ok_or(SwitchError::Scope)?;
    let native = Domain { format, boot: None };
    let root = native.root(initial);
    if !Translation::untagged(initial) || native.with_root(initial, root).is_none() {
        return Err(SwitchError::Scope);
    }
    Ok((native, initial))
}
unsafe fn admit_inactive_upper(processor: usize) -> Result<(Domain, Controls), SwitchError> {
    Translation::check(processor)?;
    let original = unsafe { Controls::current() };
    let enabled = Translation::inactive_upper(original).ok_or(SwitchError::Scope)?;
    let candidate = Controls {
        tcr: enabled,
        ..original
    };
    let format = unsafe { local_format(candidate, Root::Upper) }.ok_or(SwitchError::Scope)?;
    let native = Domain {
        format,
        boot: Some(Boot::InactiveUpper { original, enabled }),
    };
    Ok((native, original))
}
unsafe fn admit_boot_upper(
    processor: usize,
    original: Controls,
) -> Result<(Domain, Controls), SwitchError> {
    Translation::check(processor)?;
    if unsafe { Controls::current() } != original {
        return Err(SwitchError::Current);
    }
    if !Translation::active_upper(original) {
        return Err(SwitchError::Scope);
    }
    let format = unsafe { local_format(original, Root::Upper) }.ok_or(SwitchError::Scope)?;
    let native = Domain {
        format,
        boot: Some(Boot::Upper { original }),
    };
    if native.with_root(original, native.root(original)) != Some(original) {
        return Err(SwitchError::Scope);
    }
    Ok((native, original))
}
unsafe fn admit_boot_lower(
    processor: usize,
    original: Controls,
    entry: usize,
    stack_top: usize,
    vector: usize,
) -> Result<(Domain, Controls), SwitchError> {
    Translation::check(processor)?;
    if unsafe { Controls::current() } != original {
        return Err(SwitchError::Current);
    }
    let upper = unsafe { local_format(original, Root::Upper) }.ok_or(SwitchError::Scope)?;
    let path = LowerPath {
        entry,
        stack_top,
        vector,
    };
    let enabled = Translation::boot_lower(original, upper, path).ok_or(SwitchError::Scope)?;
    let format = unsafe {
        local_format(
            Controls {
                tcr: enabled,
                ..original
            },
            Root::Lower,
        )
    }
    .ok_or(SwitchError::Scope)?;
    // This is an observation through the caller's actual retained Upper
    // code mapping, not authority to change it.
    let code = Translation::boot_lower_code();
    let placed = core::ptr::with_exposed_provenance::<u8>(entry);
    if !code
        .iter()
        .enumerate()
        .all(|(index, byte)| (unsafe { placed.add(index).read_volatile() }) == *byte)
    {
        return Err(SwitchError::Scope);
    }
    let native = Domain {
        format,
        boot: Some(Boot::Lower {
            original,
            enabled,
            path,
        }),
    };
    Ok((native, original))
}

unsafe impl LocalTranslation for Translation {
    unsafe fn admit(
        processor: usize,
        request: Admission,
    ) -> Result<(Domain, Controls), SwitchError> {
        unsafe {
            match request {
                Admission::Root(selected) => admit_root(processor, selected),
                Admission::InactiveUpper => admit_inactive_upper(processor),
                Admission::Upper(original) => admit_boot_upper(processor, original),
                Admission::Lower(original, path) => {
                    admit_boot_lower(processor, original, path.entry, path.stack_top, path.vector)
                }
            }
        }
    }
    unsafe fn original_branch(
        native: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: NonNull<u64>,
        index: usize,
    ) -> Result<u64, SwitchError> {
        if index != 0 {
            return Err(SwitchError::Scope);
        }
        if !matches!(&native.boot, Some(Boot::Lower { original, .. }) if previous == *original)
            || root.addr().get() as u64 != previous.ttbr0
        {
            return Err(SwitchError::Scope);
        }
        let descriptor = unsafe { root.as_ptr().read_volatile() };
        if table.profile() != Some(native.format) {
            return Err(SwitchError::Scope);
        }
        table
            .inherited(PhysicalAddress::new(previous.ttbr0), descriptor)
            .ok_or(SwitchError::Scope)
    }
    fn check(processor: usize) -> Result<(), SwitchError> {
        if !crate::processor::startup::masked_stack()
            || try_current_processor().is_none_or(|here| here.get() != processor)
        {
            return Err(SwitchError::Context);
        }
        Ok(())
    }
    unsafe fn observe() -> Result<Controls, SwitchError> {
        Ok(unsafe { Controls::current() })
    }
    fn physical_root(scope: &Domain, controls: Controls) -> Option<PhysicalAddress> {
        if matches!(&scope.boot, Some(Boot::InactiveUpper { original, .. }) if controls == *original)
        {
            None
        } else {
            Some(scope.root(controls))
        }
    }
    fn supports_owned_lower(scope: &Domain, from: Controls, to: Controls) -> bool {
        let Some(Boot::Lower { original, .. }) = &scope.boot else {
            return false;
        };
        let boot = scope.root(*original);
        let from_root = scope.root(from);
        let to_root = scope.root(to);
        from_root != boot
            && to_root != boot
            && from_root != to_root
            && scope.with_root(*original, from_root) == Some(from)
            && scope.with_root(*original, to_root) == Some(to)
    }
    fn supports(scope: &Domain, previous: Controls, requested: Controls) -> bool {
        if matches!(&scope.boot, Some(Boot::InactiveUpper { original, .. }) if requested == *original)
        {
            return true;
        }
        if let Some(Boot::Lower { original, .. }) = &scope.boot {
            return if previous == *original {
                scope.with_root(previous, scope.root(requested)) == Some(requested)
            } else {
                requested == *original
                    && scope.with_root(*original, scope.root(previous)) == Some(previous)
            };
        }
        scope.with_root(previous, scope.root(requested)) == Some(requested)
    }
    fn prepare(scope: &Domain, previous: Controls, root: PhysicalAddress) -> Option<Controls> {
        let next = scope.with_root(previous, root)?;
        Self::supports(scope, previous, next).then_some(next)
    }
    fn prepare_peer(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        scope.prepare_owned_lower(previous, table, root)
    }
    fn prepare_table(
        scope: &Domain,
        previous: Controls,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Controls> {
        let original = match scope.boot.as_ref()? {
            Boot::InactiveUpper { original, .. } | Boot::Upper { original }
                if scope.format.root() == Root::Upper =>
            {
                *original
            }
            Boot::Lower { original, .. } if scope.format.root() == Root::Lower => *original,
            _ => return None,
        };
        if previous != original
            || root.get() == 0
            || root == scope.root(original)
            || table.profile() != Some(scope.format)
        {
            return None;
        }
        Self::prepare(scope, previous, root)
    }
    unsafe fn install(scope: &Domain, next: Controls) {
        let path = match &scope.boot {
            Some(Boot::Lower { path, .. }) => Some(*path),
            _ => None,
        };
        unsafe { Translation::install_selected(scope.format.root(), next, path) };
    }
}
