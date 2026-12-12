//! A secondary processor using the original owned tree.
//! The root remains the only editor and keeps the entire tree through withdrawal.
#[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
use super::BorrowedBranch;
use super::{TableMaterial, Usage};
use crate::memory::mmu::{
    internal::InternalFormat,
    treaty::{Context, LocalContext, SwitchError},
};
use core::{
    mem::MaybeUninit,
    sync::atomic::{
        AtomicBool, AtomicU8,
        Ordering::{AcqRel, Acquire, Release},
    },
};

const OFFERED: u8 = 0;
const CLAIMED: u8 = 1;
const INSTALLED: u8 = 2;
const RETURNED: u8 = 3;

const CLEAN: u8 = 0;
const DIRTY: u8 = 1;
const FENCING: u8 = 2;

enum Predecessor {
    Direct,
    #[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
    Inherited(BorrowedBranch),
}

/// Original, single-use installation and completion position for one remote hart.
pub struct Peer {
    #[cfg(limen_target)]
    runtime: Option<&'static super::super::layout::Plan<'static>>,
    native: Context,
    format: InternalFormat,
    #[cfg(all(limen_target, target_arch = "x86_64"))]
    predecessor: Option<crate::model::PhysicalAddress>,
    #[cfg(all(limen_target, target_arch = "x86_64"))]
    local_cr4: AtomicU8,
    #[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
    inherited: Option<BorrowedBranch>,
    stage: AtomicU8,
    fence: AtomicU8,
    closing: AtomicBool,
}

impl Peer {
    fn target(&self) -> Context {
        #[cfg(all(limen_target, target_arch = "x86_64"))]
        {
            self.native
                .with_local_cr4_flags(self.local_cr4.load(Acquire))
        }
        #[cfg(not(all(limen_target, target_arch = "x86_64")))]
        {
            self.native
        }
    }

    pub fn native_here(&self) -> Option<Context> {
        if self.stage.load(Acquire) != INSTALLED {
            return None;
        }
        let target = self.target();
        target.is_current().then_some(target)
    }

    /// Close the offer and ask an installed peer to leave its original root.
    pub fn close(&self) {
        self.closing.store(true, Release);
        let _ = self
            .stage
            .compare_exchange(OFFERED, RETURNED, AcqRel, Acquire);
    }

    #[cfg(limen_target)]
    pub fn processor(&self) -> usize {
        self.native.processor()
    }

    pub fn closing(&self) -> bool {
        self.closing.load(Acquire)
    }
    pub fn returned(&self) -> bool {
        self.stage.load(Acquire) == RETURNED
    }

    pub(super) fn changed(&self) {
        self.fence.store(DIRTY, Release);
    }
    pub(super) fn synchronized(&self) -> bool {
        self.returned() || self.fence.load(Acquire) == CLEAN
    }

    /// Bind the target processor's actual translation control before the first native write.
    ///
    /// # Safety
    /// The platform retains both working environments, excludes other users
    /// of this control and can independently drive fences and eventual exit.
    pub unsafe fn bind<'a, 'scope>(
        &self,
        control: &'a mut LocalContext<'scope>,
    ) -> Result<SharedInstallation<'_, 'a, 'scope>, SwitchError> {
        self.bind_selected(
            control,
            Predecessor::Direct,
            |control, format, root| unsafe { control.prepare_table(format, root) },
        )
    }

    /// Claim the exact published peer using the currently installed owned
    /// predecessor. No register write is issued by this claim.
    ///
    /// # Safety
    /// Keep both working environments continuous and retain the returned
    /// installation through confirmation, withdrawal or recovery.
    #[cfg(limen_target)]
    pub unsafe fn bind_over<'a, 'scope, M: TableMaterial>(
        &self,
        predecessor: &'a mut Usage<'_, 'scope, M>,
    ) -> Result<SharedInstallation<'_, 'a, 'scope>, SwitchError> {
        // A native target cannot substitute a different Shared layout,
        // even if the current PC happens to be mapped at the same address.
        match (predecessor.tree.layout.runtime, self.runtime) {
            (None, None) => {}
            (Some(a), Some(b)) if core::ptr::eq(a, b) => {}
            _ => return Err(SwitchError::Scope),
        }
        #[cfg(target_arch = "riscv64")]
        {
            let local = predecessor.scope.local_mut()?;
            local.confirmed().ok_or(SwitchError::Current)?;
            self.bind_selected(
                &mut *local.control,
                Predecessor::Direct,
                LocalContext::prepare_owned_successor,
            )
        }
        #[cfg(target_arch = "x86_64")]
        {
            let local = predecessor.scope.local_mut()?;
            local.confirmed().ok_or(SwitchError::Current)?;
            let branch = local.inherited.ok_or(SwitchError::Scope)?;
            if local.previous.root() != Some(branch.original) {
                return Err(SwitchError::Scope);
            }
            self.bind_selected(
                &mut *local.control,
                Predecessor::Inherited(branch),
                |control, format, root| unsafe { control.prepare_table(format, root) },
            )
        }
        #[cfg(target_arch = "aarch64")]
        {
            let local = predecessor.scope.local_mut()?;
            local.confirmed().ok_or(SwitchError::Current)?;
            let branch = local.inherited.ok_or(SwitchError::Scope)?;
            if local.previous.root() != Some(branch.original) {
                return Err(SwitchError::Scope);
            }
            self.bind_selected(
                &mut *local.control,
                Predecessor::Inherited(branch),
                LocalContext::prepare_owned_lower,
            )
        }
        #[cfg(not(any(
            target_arch = "riscv64",
            target_arch = "x86_64",
            target_arch = "aarch64"
        )))]
        {
            let _ = predecessor;
            Err(SwitchError::Scope)
        }
    }

    fn bind_selected<'a, 'scope>(
        &self,
        control: &'a mut LocalContext<'scope>,
        source: Predecessor,
        prepare: impl FnOnce(
            &LocalContext<'scope>,
            InternalFormat,
            crate::model::PhysicalAddress,
        ) -> Result<Context, SwitchError>,
    ) -> Result<SharedInstallation<'_, 'a, 'scope>, SwitchError> {
        let previous = control.current().ok_or(SwitchError::Unconfirmed)?;
        #[cfg(not(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64"))))]
        let _ = source;
        #[cfg(all(limen_target, target_arch = "x86_64"))]
        {
            // Native Boot attachment still requires its exact predecessor.
            // The owned path accepts only the same live inherited slot and
            // descriptor. Accessed is the only mutable non-leaf hardware bit.
            let allowed = match source {
                Predecessor::Direct => previous.root() == self.predecessor,
                Predecessor::Inherited(branch) => {
                    self.predecessor == Some(branch.original)
                        && self.inherited.is_some_and(|target| {
                            target.original == branch.original
                                && target.index == branch.index
                                && target.descriptor & !(1 << 5) == branch.descriptor & !(1 << 5)
                        })
                }
            };
            if !allowed {
                return Err(SwitchError::Scope);
            }
        }
        #[cfg(all(limen_target, target_arch = "aarch64"))]
        let owned_lower = match source {
            Predecessor::Direct => false,
            Predecessor::Inherited(branch) => {
                // An owned Lower can cross only under the same retained
                // branch. Native preparation also compares the fixed Upper
                // and all remaining controls against the published target.
                if self.inherited.is_none_or(|target| {
                    target.original != branch.original
                        || target.index != branch.index
                        || target.descriptor != branch.descriptor
                }) {
                    return Err(SwitchError::Scope);
                }
                true
            }
        };
        let candidate = prepare(
            control,
            self.format,
            self.native.root().ok_or(SwitchError::Scope)?,
        )?;
        let expected = self.native;
        #[cfg(all(limen_target, target_arch = "x86_64"))]
        let expected = expected.with_local_cr4_flags(candidate.local_cr4_flags());
        if !previous.is_current() || candidate != expected || self.closing() {
            return Err(SwitchError::Scope);
        }
        self.stage
            .compare_exchange(OFFERED, CLAIMED, AcqRel, Acquire)
            .map_err(|_| SwitchError::Current)?;
        #[cfg(all(limen_target, target_arch = "x86_64"))]
        self.local_cr4.store(candidate.local_cr4_flags(), Release);
        Ok(SharedInstallation {
            peer: self,
            control,
            previous,
            installed: false,
            #[cfg(all(limen_target, target_arch = "aarch64"))]
            owned_lower,
        })
    }
}

/// Linear control of the original secondary installation. A dropped worker
/// leaves its root pinned. The platform retains this position until withdrawal.
#[must_use]
pub struct SharedInstallation<'peer, 'a, 'scope> {
    peer: &'peer Peer,
    control: &'a mut LocalContext<'scope>,
    previous: Context,
    installed: bool,
    #[cfg(all(limen_target, target_arch = "aarch64"))]
    owned_lower: bool,
}

impl SharedInstallation<'_, '_, '_> {
    #[cfg(limen_target)]
    pub fn installed_target(&self) -> Option<Context> {
        self.installed.then(|| self.peer.native_here()).flatten()
    }

    #[cfg(limen_target)]
    pub fn installed_pair(&self) -> Option<(Context, &Peer, Context)> {
        Some((self.previous, self.peer, self.installed_target()?))
    }

    #[cfg(limen_target)]
    pub fn restored_predecessor(&self) -> bool {
        self.peer.returned()
            && !self.installed
            && self.control.current() == Some(self.previous)
            && self.previous.is_current()
    }

    /// # Safety
    /// Maintain the continuity and stop guarantees from bind across retries.
    pub unsafe fn install(&mut self) -> Result<(), SwitchError> {
        if self.peer.stage.load(Acquire) != CLAIMED || self.peer.closing() {
            return Err(SwitchError::Current);
        }
        unsafe { self.switch(self.previous, self.peer.target()) }?;
        unsafe { self.control.synchronize_instructions() };
        self.installed = true;
        self.peer.stage.store(INSTALLED, Release);
        Ok(())
    }

    /// Service edits on this actual hart. A concurrent new PTE write dirties
    /// the slot again, so an earlier fence cannot confirm the newer write.
    pub fn synchronize(&mut self) -> Result<bool, SwitchError> {
        if !self.installed || self.peer.native_here().is_none() {
            return Err(SwitchError::Current);
        }
        if self.peer.fence.load(Acquire) == CLEAN {
            return Ok(true);
        }
        // Acquire the publisher's descriptor writes. A later publication
        // sets DIRTY again and defeats the acknowledgment below.
        self.peer.fence.swap(FENCING, AcqRel);
        unsafe {
            self.control.synchronize_tree(self.peer.target())?;
            self.control.synchronize_instructions();
        }
        Ok(self
            .peer
            .fence
            .compare_exchange(FENCING, CLEAN, AcqRel, Acquire)
            .is_ok())
    }

    /// # Safety
    /// Stop or finish all Units retained on this hart, exclude re-entry, and
    /// preserve both roots through the native switch and final readback.
    pub unsafe fn withdraw(&mut self) -> Result<(), SwitchError> {
        if self.peer.returned() {
            return Ok(());
        }
        self.peer.close();
        if !self.installed && self.control.pending().is_some() {
            unsafe { self.switch(self.previous, self.peer.target()) }?;
            self.installed = true;
        }
        if self.installed {
            unsafe { self.switch(self.peer.target(), self.previous) }?;
            self.installed = false;
        }
        // Drain the previous root's accesses and table walks on this hart
        // before allowing its owner to reclaim storage. Retry on uncertainty.
        unsafe { self.control.synchronize_tree(self.previous) }?;
        self.peer.stage.store(RETURNED, Release);
        Ok(())
    }

    unsafe fn switch(&mut self, from: Context, to: Context) -> Result<(), SwitchError> {
        match self.control.pending() {
            Some(pair) if pair == (from, to) => unsafe {
                self.control.retry()?;
            },
            Some(_) => return Err(SwitchError::Unconfirmed),
            #[cfg(all(limen_target, target_arch = "aarch64"))]
            None if self.owned_lower => unsafe {
                self.control.install_owned_lower(from, to)?;
            },
            None => unsafe {
                self.control.install(from, to)?;
            },
        }
        Ok(())
    }
}

/// Resident registry positions for the exact native Users of one root.
pub struct PeerSlots<const N: usize> {
    entries: [Option<&'static Peer>; N],
}

impl<const N: usize> PeerSlots<N> {
    pub const fn new() -> Self {
        Self { entries: [None; N] }
    }
}

impl<const N: usize> Default for PeerSlots<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    pub fn needs_peer_slots(&self) -> bool {
        self.peers.is_empty() && self.installed().is_some()
    }

    /// Pay for secondary positions on the confirmed root before offering
    /// any native Peer. The original Usage retains the entire supplied span.
    pub fn supply_peer_slots<const N: usize>(
        &mut self,
        supply: &'static mut PeerSlots<N>,
    ) -> Result<(), &'static mut PeerSlots<N>> {
        if N == 0 || !self.needs_peer_slots() {
            return Err(supply);
        }
        self.peers = &mut supply.entries;
        Ok(())
    }

    /// Offer this installed root in a previously supplied native position.
    ///
    /// # Safety
    /// The platform qualifies every mapping, memory attribute, stack and
    /// handler for the target. Quiesce accesses across edits, drive local
    /// fences and preserve the original working environments through withdrawal.
    pub unsafe fn share_processor(
        &mut self,
        processor: usize,
        slot: &'static mut MaybeUninit<Peer>,
    ) -> Result<&'static Peer, SwitchError> {
        self.share(processor, slot).map(|(_, peer)| peer)
    }

    pub fn share(
        &mut self,
        processor: usize,
        slot: &'static mut MaybeUninit<Peer>,
    ) -> Result<(usize, &'static Peer), SwitchError> {
        let (_, local) = self.installed().ok_or(SwitchError::Current)?;
        if self.tree.layout.runtime.is_some_and(|layout| {
            layout
                .slot(crate::processor::ProcessorId::new(processor))
                .is_none()
        }) || processor == local.processor()
            || self.has_pending_edit()
            || self
                .peers
                .iter()
                .flatten()
                .any(|p| !p.returned() && p.native.processor() == processor)
        {
            return Err(SwitchError::Scope);
        }
        let index = self
            .peers
            .iter()
            .position(|p| p.is_none_or(Peer::returned))
            .ok_or(SwitchError::Scope)?;
        let peer = slot.write(Peer {
            #[cfg(limen_target)]
            runtime: self.tree.layout.runtime,
            native: local.on_processor(processor),
            format: self.tree.root.table.format,
            #[cfg(all(limen_target, target_arch = "x86_64"))]
            predecessor: self.scope.local()?.previous.root(),
            #[cfg(all(limen_target, target_arch = "x86_64"))]
            local_cr4: AtomicU8::new(0),
            #[cfg(all(limen_target, any(target_arch = "x86_64", target_arch = "aarch64")))]
            inherited: self.scope.local()?.inherited,
            stage: AtomicU8::new(OFFERED),
            fence: AtomicU8::new(CLEAN),
            closing: AtomicBool::new(false),
        });
        self.peers[index] = Some(peer);
        Ok((index, peer))
    }
}

native_fixture! {
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64", target_arch = "aarch64"))]
    #[path = "../../../../../tests/memory/mmu/internal/issued_peer.rs"]
    mod issued_verification;
}

native_fixture! {
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    #[path = "../../../../../tests/memory/mmu/internal/owned_peer_scope.rs"]
    mod verification;
}

native_fixture! {
    #[path = "../../../../../tests/memory/mmu/internal/funded_peer_switch.rs"]
    mod funded_verification;
}
