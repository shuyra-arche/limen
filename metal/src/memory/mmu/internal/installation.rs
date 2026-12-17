//! Confirmed installation of the original local CPU translation context.

use crate::memory::mmu::treaty::SwitchError;

pub use bound::{Context, LocalContext, LocalInstall};

mod bound {
    use super::{Installation, SwitchError};
    use crate::memory::mmu::internal::{
        InternalFormat, Native, native_installation::NativeInstallation,
    };
    use crate::model::PhysicalAddress;
    use core::marker::PhantomData;

    type Controls = <Native as NativeInstallation>::Controls;
    type Profile = <Native as NativeInstallation>::Profile;
    #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
    type Preparation = <Native as NativeInstallation>::Preparation;

    /// Copyable description of the native state of one admitted local scope.
    /// Installation requires the original authority, table trees and continuity.
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct Context {
        processor: usize,
        profile: Profile,
        controls: Controls,
        root: Option<PhysicalAddress>,
    }

    impl Context {
        pub(in crate::memory::mmu::internal) fn on_processor(self, processor: usize) -> Self {
            Self { processor, ..self }
        }

        pub(in crate::memory::mmu::internal) fn local_flags(self) -> u8 {
            Native::local_flags(self.controls)
        }
        pub(in crate::memory::mmu::internal) fn with_local_flags(mut self, flags: u8) -> Self {
            self.controls = Native::with_local_flags(self.controls, flags);
            self
        }

        pub fn root(self) -> Option<PhysicalAddress> {
            self.root
        }

        /// Verify the actual local controls, not merely the last recorded write.
        pub fn is_current(self) -> bool {
            Native::check(self.processor).is_ok()
                && unsafe { Native::observe() } == Ok(self.controls)
        }

        /// The original live RV64 interrupt already verifies its processor
        /// and masked native entry; it does not grant ordinary protection.
        #[cfg(target_arch = "riscv64")]
        #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
        pub(crate) fn is_current_on_interrupt(
            self,
            interrupt: &crate::processor::treaty::Interrupt<'_>,
        ) -> bool {
            self.processor == interrupt.processor().get()
                && unsafe { Native::observe() } == Ok(self.controls)
        }

        pub fn processor(self) -> usize {
            self.processor
        }
    }

    /// Hardware readback of this local installation and its original context.
    /// Storage, mapping and residency retirement require separate evidence.
    #[derive(Debug, Eq, PartialEq)]
    pub struct LocalInstall {
        processor: usize,
        previous: Context,
        installed: Context,
    }

    impl LocalInstall {
        pub fn processor(&self) -> usize {
            self.processor
        }

        pub fn previous(&self) -> Context {
            self.previous
        }

        pub fn installed(&self) -> Context {
            self.installed
        }
    }

    /// Bound access to the original processor's supported translation controls.
    /// Only its native admission may establish this local installation scope.
    #[must_use]
    pub struct LocalContext<'scope> {
        native: Native,
        installation: Installation<Controls>,
        local: PhantomData<(&'scope (), *mut ())>,
    }

    impl<'scope> LocalContext<'scope> {
        #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
        pub(in crate::memory::mmu::internal) fn bind(
            processor: usize,
            native: Native,
            initial: Controls,
        ) -> Self {
            Self {
                native,
                installation: Installation::new(processor, initial),
                local: PhantomData,
            }
        }

        fn describe(&self, controls: Controls) -> Context {
            Context {
                processor: self.installation.processor(),
                profile: self.native.profile(),
                controls,
                root: self.native.physical_root(controls),
            }
        }

        pub(in crate::memory::mmu::internal) fn processor(&self) -> usize {
            self.installation.processor()
        }

        /// Last confirmed context, absent while the original write is unsettled.
        pub fn current(&self) -> Option<Context> {
            self.installation
                .current()
                .map(|value| self.describe(value))
        }

        /// Both exact contexts retained during an uncertain installation.
        pub fn pending(&self) -> Option<(Context, Context)> {
            self.installation
                .pending()
                .map(|(previous, requested)| (self.describe(previous), self.describe(requested)))
        }

        /// Qualify the supplied owned table using the selected native scope.
        ///
        /// # Safety
        /// The original owner retains the exact root and establishes access
        /// continuity, table visibility and the native admission conditions.
        pub(crate) unsafe fn prepare_table(
            &self,
            table: InternalFormat,
            root: PhysicalAddress,
        ) -> Result<Context, SwitchError> {
            let previous = self
                .installation
                .current()
                .ok_or(SwitchError::Unconfirmed)?;
            let next = self
                .native
                .prepare_table(previous, table, root)
                .ok_or(SwitchError::Scope)?;
            Ok(self.describe(next))
        }

        pub(in crate::memory::mmu::internal) fn prepare_owned_successor(
            &self,
            table: InternalFormat,
            root: PhysicalAddress,
        ) -> Result<Context, SwitchError> {
            let (native, previous) = self.confirmed_native()?;
            let next = native
                .prepare_successor(previous, table, root)
                .ok_or(SwitchError::Scope)?;
            Ok(self.describe(next))
        }

        pub(in crate::memory::mmu::internal) fn prepare_owned_peer(
            &self,
            table: InternalFormat,
            root: PhysicalAddress,
        ) -> Result<Context, SwitchError> {
            let (native, previous) = self.confirmed_native()?;
            let next = native
                .prepare_peer(previous, table, root)
                .ok_or(SwitchError::Scope)?;
            Ok(self.describe(next))
        }

        /// Pure preparation using the real native input shape. The public
        /// native operation retains its own safety contract.
        #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
        pub(in crate::memory::mmu::internal) fn prepare_native(
            &self,
            input: Preparation,
        ) -> Result<Context, SwitchError> {
            let previous = self
                .installation
                .current()
                .ok_or(SwitchError::Unconfirmed)?;
            let next = self
                .native
                .prepare(previous, input)
                .ok_or(SwitchError::Scope)?;
            Ok(self.describe(next))
        }

        /// Observe exactly the retained local controls, or reject. Neither
        /// observing nor borrowing the native scope grants another installation.
        pub(in crate::memory::mmu::internal) fn confirmed_native(
            &self,
        ) -> Result<(&Native, Controls), SwitchError> {
            Native::check(self.installation.processor())?;
            let previous = self
                .installation
                .current()
                .ok_or(SwitchError::Unconfirmed)?;
            let observed = unsafe { Native::observe() }?;
            if observed != previous {
                return Err(SwitchError::Current);
            }
            Ok((&self.native, observed))
        }

        /// Install the prepared context and complete its local native maintenance.
        ///
        /// # Safety
        /// The original owners keep both actual table trees and all code,
        /// stacks, handlers and data used across the transition live and
        /// coherent. Retain the native admission obligations for both contexts
        /// through any unconfirmed effect, including other roots or tag users.
        /// Instruction visibility and remote synchronization remain with their
        /// respective owners.
        pub unsafe fn install(
            &mut self,
            expected: Context,
            requested: Context,
        ) -> Result<LocalInstall, SwitchError> {
            unsafe { self.issue_installation(expected, requested) }?;
            self.settle(unsafe { Native::observe() }?)
        }

        /// Continue a retained Usage or Peer switch. Only a fresh issue
        /// selects the admission rule. An issued pair owns its original
        /// recovery path regardless of the direction of the next request.
        ///
        /// # Safety
        /// Keep the same two trees and execution scope through settlement.
        /// An owned Lower switch also retains its independent Upper.
        pub(in crate::memory::mmu::internal) unsafe fn install_or_retry(
            &mut self,
            expected: Context,
            requested: Context,
            owned_lower: bool,
        ) -> Result<LocalInstall, SwitchError> {
            match self.pending() {
                Some(pair) if pair == (expected, requested) => unsafe { self.retry() },
                Some(_) => Err(SwitchError::Unconfirmed),
                None if owned_lower => {
                    unsafe { self.issue_owned_lower(expected, requested) }?;
                    self.settle(unsafe { Native::observe() }?)
                }
                None => unsafe { self.install(expected, requested) },
            }
        }

        // Register the exact pair before the native write. The same original
        // operation remains pending until a separate readback settles it.
        pub(in crate::memory::mmu::internal) unsafe fn issue_installation(
            &mut self,
            expected: Context,
            requested: Context,
        ) -> Result<(), SwitchError> {
            unsafe { self.issue_selected(expected, requested, Native::supports) }
        }

        unsafe fn issue_selected(
            &mut self,
            expected: Context,
            requested: Context,
            supports: impl FnOnce(&Native, Controls, Controls) -> bool,
        ) -> Result<(), SwitchError> {
            Native::check(self.installation.processor())?;
            let previous = self
                .installation
                .current()
                .ok_or(SwitchError::Unconfirmed)?;
            if self.describe(previous) != expected {
                return Err(SwitchError::Current);
            }
            if self.describe(requested.controls) != requested
                || !supports(&self.native, previous, requested.controls)
            {
                return Err(SwitchError::Scope);
            }
            let observed = unsafe { Native::observe() }?;
            self.installation
                .issue(previous, observed, requested.controls)?;
            unsafe { self.native.install(requested.controls) };
            Ok(())
        }

        // Both owned Lower directions use the original local pending receipt.
        pub(in crate::memory::mmu::internal) unsafe fn issue_owned_lower(
            &mut self,
            expected: Context,
            requested: Context,
        ) -> Result<(), SwitchError> {
            unsafe { self.issue_selected(expected, requested, Native::supports_owned_lower) }
        }

        /// Confirm the installed controls of the original pending operation.
        /// Observation does not issue another native write or prove retirement.
        pub fn confirm(&mut self) -> Result<LocalInstall, SwitchError> {
            Native::check(self.installation.processor())?;
            self.installation.pending().ok_or(SwitchError::Current)?;
            self.settle(unsafe { Native::observe() }?)
        }

        /// Retry only the exact retained installation on its original processor.
        /// If its target is already observed, settle the original operation.
        ///
        /// # Safety
        /// Keep the original switch's ownership, mappings and ordering live.
        /// No unrelated operation may have used its controls.
        pub unsafe fn retry(&mut self) -> Result<LocalInstall, SwitchError> {
            Native::check(self.installation.processor())?;
            let observed = unsafe { Native::observe() }?;
            if let Some(next) = self.installation.retry(observed)? {
                unsafe { self.native.install(next) };
                self.settle(unsafe { Native::observe() }?)
            } else {
                self.settle(observed)
            }
        }

        fn settle(&mut self, observed: Controls) -> Result<LocalInstall, SwitchError> {
            let (previous, installed) = self.installation.complete(observed)?;
            Ok(LocalInstall {
                processor: self.installation.processor(),
                previous: self.describe(previous),
                installed: self.describe(installed),
            })
        }

        // Maintenance needs an already active context. An unsettled
        // installation therefore rejects as Current before any effect.
        fn check_maintenance(&self, expected: Context) -> Result<(), SwitchError> {
            let (_, observed) = self.confirmed_native().map_err(|error| match error {
                SwitchError::Unconfirmed => SwitchError::Current,
                other => other,
            })?;
            if self.describe(observed) != expected {
                return Err(SwitchError::Current);
            }
            Ok(())
        }

        /// Synchronize one actual leaf under the same confirmed local scope.
        /// A context change is not a substitute for this completion.
        pub(crate) unsafe fn synchronize_leaf(
            &self,
            expected: Context,
            address: crate::model::InternalAddress,
            executable: bool,
        ) -> Result<(), SwitchError> {
            self.check_maintenance(expected)?;
            unsafe { self.native.synchronize_leaf(address) };
            if executable {
                unsafe { self.native.synchronize_instructions() };
            }
            if !expected.is_current() {
                return Err(SwitchError::Unconfirmed);
            }
            Ok(())
        }

        pub(in crate::memory::mmu::internal) unsafe fn synchronize_instructions(&self) {
            unsafe { self.native.synchronize_instructions() };
        }

        /// Order the initialized private child before its non-leaf Make.
        pub(crate) unsafe fn order_table(&self) {
            unsafe { self.native.order_table() };
        }

        /// Complete non-leaf publication over the original local tree.
        pub(crate) unsafe fn synchronize_tree(&self, expected: Context) -> Result<(), SwitchError> {
            self.check_maintenance(expected)?;
            unsafe { self.native.synchronize_tree() };
            if !expected.is_current() {
                return Err(SwitchError::Unconfirmed);
            }
            Ok(())
        }

        pub(in crate::memory::mmu::internal) unsafe fn original_branch(
            &self,
            table: InternalFormat,
            page: core::ptr::NonNull<u64>,
            index: usize,
        ) -> Result<u64, SwitchError> {
            let (native, previous) = self.confirmed_native()?;
            unsafe { native.original_branch(previous, table, page, index) }
        }

        pub(in crate::memory::mmu::internal) unsafe fn release_boot_predecessor(
            &mut self,
            previous: Context,
            current: Context,
            root: PhysicalAddress,
        ) -> Result<Context, SwitchError> {
            if previous.root != Some(root)
                || self.native.boot_predecessor() != Some(previous.controls)
            {
                return Err(SwitchError::Scope);
            }
            // Complete all local walks and invalidate all translations for
            // the original ASID-zero tree before dropping its restore path.
            unsafe { self.synchronize_tree(current) }?;
            let retired = self.native.release_boot().ok_or(SwitchError::Scope)?;
            Ok(self.describe(retired))
        }
    }
}

enum State<C> {
    Current(C),
    Issued { previous: C, requested: C },
}

/// Tracks a local installation and the observations needed to confirm it.
/// Constructing the record grants no access to native controls.
pub struct Installation<C> {
    processor: usize,
    state: State<C>,
}

impl<C: Copy + Eq> Installation<C> {
    pub fn new(processor: usize, current: C) -> Self {
        Self {
            processor,
            state: State::Current(current),
        }
    }

    pub fn processor(&self) -> usize {
        self.processor
    }

    pub fn current(&self) -> Option<C> {
        match self.state {
            State::Current(current) => Some(current),
            State::Issued { .. } => None,
        }
    }

    pub fn pending(&self) -> Option<(C, C)> {
        match self.state {
            State::Current(_) => None,
            State::Issued {
                previous,
                requested,
            } => Some((previous, requested)),
        }
    }

    pub fn issue(&mut self, expected: C, observed: C, requested: C) -> Result<(), SwitchError> {
        let previous = self.current().ok_or(SwitchError::Unconfirmed)?;
        if previous != expected || previous != observed {
            return Err(SwitchError::Current);
        }
        self.state = State::Issued {
            previous,
            requested,
        };
        Ok(())
    }

    /// Return the original requested controls only if they still need reapplying.
    /// An exact observation of the requested controls can settle without a write.
    pub fn retry(&self, observed: C) -> Result<Option<C>, SwitchError> {
        let (previous, requested) = self.pending().ok_or(SwitchError::Current)?;
        if observed == requested {
            Ok(None)
        } else if observed == previous {
            Ok(Some(requested))
        } else {
            Err(SwitchError::Unconfirmed)
        }
    }

    /// Called after the original native write and maintenance have finished.
    pub fn complete(&mut self, observed: C) -> Result<(C, C), SwitchError> {
        let (previous, requested) = self.pending().ok_or(SwitchError::Current)?;
        if observed != requested {
            return Err(SwitchError::Unconfirmed);
        }
        self.state = State::Current(requested);
        Ok((previous, requested))
    }
}

#[cfg(test)]
#[path = "../../../../tests/memory/mmu/installation.rs"]
mod tests;
