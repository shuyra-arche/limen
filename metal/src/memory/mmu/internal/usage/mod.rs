//! Retain an owned tree through its original local native root installation.

use super::{
    InternalFormat, LocalTableError, OwnedTable as TableStore, descriptor,
    format::BorrowedBranch,
    table::{TablePage, private_entry},
};
use crate::memory::mmu::{
    table::{
        self, Node, TableError, TableId,
        retirement::{self, TableProgress},
    },
    treaty::{Context, LocalContext, SwitchError, TableMaterial},
};
use crate::model::{InternalAddress, InternalRange};

mod control;
mod edit;
#[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
mod firmware_branch;
mod installation;
mod local;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
mod owned_lower;
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
pub use owned_lower::LowerSwitch;
mod path;
mod peer;
mod prune;
mod retained;
mod supply;

pub use control::Control;
pub use edit::{Translation, TranslationPhase};
pub use local::Prefixes;
pub use peer::{Peer, PeerSlots, SharedInstallation};
pub use retained::{QualifiedRoot, RootRetirement};

use installation::{Installation, Phase};

type Exposure = table::Exposure<Option<BorrowedBranch>>;

// Only a live local use retains the original processor control. Final
// tree settlement has no local installation to consult or move.
enum Scope<'control, 'scope> {
    Local(Installation<'control, 'scope>),
    Finished,
    Retiring,
    Retired,
}

impl<'control, 'scope> Scope<'control, 'scope> {
    fn local(&self) -> Result<&Installation<'control, 'scope>, SwitchError> {
        match self {
            Self::Local(local) => Ok(local),
            _ => Err(SwitchError::Current),
        }
    }

    fn local_mut(&mut self) -> Result<&mut Installation<'control, 'scope>, SwitchError> {
        match self {
            Self::Local(local) => Ok(local),
            _ => Err(SwitchError::Current),
        }
    }
}

/// The original owned root and its exclusive Processor control scope.
/// Dropping the handle leaves the table retained.
#[must_use]
pub struct Usage<'control, 'scope, M: TableMaterial> {
    tree: QualifiedRoot<M>,
    scope: Scope<'control, 'scope>,
    peers: &'static mut [Option<&'static Peer>],
    loans: Option<&'static mut Prefixes>,
    translations: usize,
    supply: Option<supply::Pending<M>>,
    pruning: Option<prune::Pruning<M>>,
    retirement: retirement::Traversal<M, InternalFormat>,
}

impl<'control, 'scope, M: TableMaterial> Usage<'control, 'scope, M> {
    /// Retain the original owned tree before publishing its native address.
    ///
    /// # Safety
    /// The caller keeps the original working mappings of every table page,
    /// the original context and all affected leaves valid. This processor
    /// exclusively owns the local installation and no other processor or
    /// device walks this tree except a secondary hart subsequently admitted by the original owner. The actual mappings preserve code, stacks,
    /// handlers, tables and live data across both switches; executable and
    /// writable image ranges must retain their distinct permissions.
    pub unsafe fn prepare(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        mode: M::Mode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        unsafe { Self::retain(table, id, control, mode, None) }
    }

    /// Prepare a local target under a live, owned predecessor. This does
    /// not grant the right to retire a boot root or reopen an early scope.
    ///
    /// # Safety
    /// Respect the same retention and exclusion contract as prepare. The
    /// predecessor yields its local control to this installation through
    /// each switch and remains resident until the final return.
    pub unsafe fn prepare_successor(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        lender: &Usage<'_, '_, M>,
        mode: M::Mode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        let (_, previous) = lender.installed().ok_or(SwitchError::Current)?;
        if control.current() != Some(previous)
            || lender.tree.root.table.format != table.format
            || lender.has_pending_edit()
            || lender.tree.root.id() == id
        {
            return Err(SwitchError::Scope.into());
        }
        let (tree, next) = QualifiedRoot::freeze(table, id, mode, None, |physical| {
            #[cfg(limen_handoff = "sbi")]
            {
                control.prepare_owned_successor(table.format, physical)
            }
            #[cfg(not(limen_handoff = "sbi"))]
            unsafe {
                control.prepare_table(table.format, physical)
            }
        })?;
        Ok(Self::from_tree(tree, control, previous, next))
    }

    /// Retain one actual supervisor subtree of the original IA-32e root
    /// together with this private successor. The original entry is not edited.
    ///
    /// # Safety
    /// In addition to prepare, original is the live retained identity
    /// mapping of the confirmed CR3 page. The selected subtree covers every
    /// inherited live access and its actual owner keeps all descendant
    /// storage, permissions, attributes and mappings stable and resident
    /// until the successor has been withdrawn and the borrow detached.
    /// No software edits those descriptors; native A/D updates are allowed.
    /// Other original roots and CPUs retain their own independent obligations.
    #[cfg(all(limen_handoff = "uefi", target_arch = "x86_64"))]
    pub unsafe fn prepare_shared(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        original: core::ptr::NonNull<u64>,
        index: usize,
        mode: M::Mode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        let previous = control.current().ok_or(SwitchError::Unconfirmed)?;
        let root = previous.root().ok_or(TableError::Scope)?;
        let descriptor = unsafe { control.original_branch(table.format, original, index) }?;
        let borrowed = BorrowedBranch {
            original: root,
            index,
            descriptor,
        };
        unsafe { Self::retain(table, id, control, mode, Some(borrowed)) }
    }

    /// Borrow slot zero from the qualified Arm boot Lower predecessor.
    /// The new root owns its remaining layout, not the borrowed subtree.
    ///
    /// # Safety
    /// The predecessor and entire original shared subtree remain stable
    /// and retained until native withdrawal and settlement. Keep the
    /// independently held Upper and the admitted high switch path live.
    #[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
    pub unsafe fn prepare_boot_lower(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        original: core::ptr::NonNull<u64>,
        mode: M::Mode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        let previous = control.current().ok_or(SwitchError::Unconfirmed)?;
        let branch = BorrowedBranch {
            original: previous.root().ok_or(SwitchError::Scope)?,
            index: 0,
            descriptor: unsafe { control.boot_lower_branch(table.format, original) }?,
        };
        unsafe { Self::retain(table, id, control, mode, Some(branch)) }
    }

    unsafe fn retain(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        mode: M::Mode,
        borrowed: Option<BorrowedBranch>,
    ) -> Result<Self, LocalTableError<M::Error>> {
        let previous = control.current().ok_or(SwitchError::Unconfirmed)?;
        if borrowed.is_some_and(|branch| previous.root() != Some(branch.original)) {
            return Err(TableError::Scope.into());
        }
        let (tree, next) = QualifiedRoot::freeze(table, id, mode, borrowed, |physical| unsafe {
            control.prepare_table(table.format, physical)
        })?;
        let result = Self::from_tree(tree, control, previous, next);
        #[cfg(limen_handoff = "uefi")]
        let result = {
            let mut result = result;
            result.scope.local_mut().expect("new local use").inherited = borrowed;
            result
        };
        Ok(result)
    }

    fn from_tree(
        tree: QualifiedRoot<M>,
        control: &'control mut LocalContext<'scope>,
        previous: Context,
        next: Context,
    ) -> Self {
        let retirement = retirement::Traversal::new(tree.root.table, tree.root.id());
        Usage {
            tree,
            scope: Scope::Local(Installation::prepare(control, previous, next)),
            peers: &mut [],
            loans: None,
            translations: 0,
            supply: None,
            pruning: None,
            retirement,
        }
    }
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    /// Withdraw the boot-only predecessor under its original installed owner.
    pub unsafe fn retire_boot_predecessor(
        &mut self,
        root: crate::model::PhysicalAddress,
    ) -> Result<(), SwitchError> {
        #[cfg(limen_handoff = "sbi")]
        {
            if self.has_live_peer() || self.has_pending_edit() {
                return Err(SwitchError::Scope);
            }
            let local = self.scope.local_mut()?;
            let current = local.confirmed().ok_or(SwitchError::Current)?;
            local.previous = unsafe {
                local
                    .control
                    .release_boot_predecessor(local.previous, current, root)
            }?;
            Ok(())
        }
        #[cfg(not(limen_handoff = "sbi"))]
        {
            let _ = root;
            Err(SwitchError::Scope)
        }
    }

    pub fn root_id(&self) -> Option<TableId> {
        (!matches!(self.scope, Scope::Retired)).then_some(self.tree.root.id())
    }

    pub fn has_live_peer(&self) -> bool {
        self.peers.iter().flatten().any(|peer| !peer.returned())
    }

    fn local_phase(&self) -> Option<Phase> {
        self.scope.local().ok().map(|local| local.phase)
    }

    /// Evidence from this original installed and retained root.
    pub fn installed(&self) -> Option<(TableId, Context)> {
        let native = self.scope.local().ok()?.confirmed()?;
        Some((self.tree.root.id(), native))
    }

    pub fn has_translations(&self) -> bool {
        self.translations != 0
    }

    #[cfg(limen_handoff = "sbi")]
    pub(super) fn installed_format(&self) -> InternalFormat {
        self.tree.root.table.format
    }

    /// Seal the shared reservations into the original frozen root. Keep
    /// them through native withdrawal, rebinding and unconfirmed effects.
    ///
    /// # Safety
    /// The original image populated this exact tree from the supplied plan
    /// and retained its fixed mappings and every inherited branch. Do not
    /// expose the tree to any CPU before attaching the plan.
    pub unsafe fn retain_layout(
        &mut self,
        plan: &'static super::layout::Plan<'static>,
    ) -> Result<(), TableError<M::Error>> {
        if self.tree.layout.runtime.is_some()
            || !matches!(self.scope.local(),Ok(local) if local.phase==Phase::Prepared)
        {
            return Err(TableError::State);
        }
        self.tree.layout.runtime = Some(plan);
        Ok(())
    }

    pub fn private_conflict(&self, range: InternalRange) -> Option<u128> {
        self.tree
            .layout
            .runtime
            .and_then(|layout| layout.conflict(range))
    }

    pub fn supports_window(&self, range: InternalRange) -> bool {
        self.tree.root.table.format.is_canonical_range(range)
    }

    pub fn supports_user_window(&self, range: InternalRange) -> bool {
        self.tree.root.table.format.admits_user_range(range)
    }

    /// Admit an original vacant layout range or an exactly checked vacant
    /// interval of one already owned leaf table. Borrowed firmware paths
    /// never qualify. The exclusive Usage owner preserves the layout
    /// check until the Nest commits its address reservation.
    pub fn admits_span(
        &self,
        range: InternalRange,
        mode: M::Mode,
    ) -> Result<bool, TableError<M::Error>> {
        if self.installed().is_none() || self.has_pending_edit() {
            return Ok(false);
        }
        let first = range.start();
        let last = InternalAddress::new(range.end().get() - 1);
        let level = self.tree.root.table.level;
        let format = self.tree.root.table.format;
        if !format.is_canonical_range(range) || self.private_conflict(range).is_some() {
            return Ok(false);
        }
        let indices = (format.index(first, level), format.index(last, level));
        let (Some(start), Some(end)) = indices else {
            return Ok(false);
        };
        if start <= end
            && end < descriptor::TABLE_ENTRIES
            && (start..=end)
                .all(|index| self.tree.layout.available[index / 64] & (1 << (index % 64)) != 0)
        {
            return Ok(true);
        }
        self.vacant_range(first, last, mode)
    }

    /// Advance the actual native withdrawal and whole-tree settlement.
    /// This owner is exclusive and must remain in its durable receiving
    /// position through every unfinished effect and return.
    ///
    /// # Safety
    /// All recoverable users have ended. The platform has independently
    /// excluded other native/software/device access to the owned tree,
    /// apart from the verified continuity needed to restore its predecessor.
    pub unsafe fn advance_retirement(
        &mut self,
        mode: M::Mode,
    ) -> Result<TableProgress, LocalTableError<M::Error>> {
        for peer in self.peers.iter().flatten() {
            peer.close();
        }
        if self.has_live_peer() {
            return Ok(TableProgress::Pending);
        }
        if self.has_pending_supply() {
            unsafe { self.advance_supply(mode) }?;
            return Ok(TableProgress::Pending);
        }
        if self.has_pending_prune() {
            unsafe { self.advance_prune(mode) }?;
            return Ok(TableProgress::Pending);
        }
        match &self.scope {
            Scope::Local(local) => match local.phase {
                Phase::Installed | Phase::Restoring => unsafe { self.restore() }?,
                Phase::Restored => {
                    self.release_exposure(mode, Exposure::Retiring(self.tree.root.id()))?;
                    self.scope = Scope::Retiring;
                }
                _ => return Err(TableError::State.into()),
            },
            Scope::Retiring => {
                if self.retirement.advance(mode)? == TableProgress::Complete {
                    self.scope = Scope::Retired;
                    return Ok(TableProgress::Complete);
                }
            }
            Scope::Retired => return Ok(TableProgress::Complete),
            Scope::Finished => return Err(TableError::State.into()),
        }
        Ok(TableProgress::Pending)
    }

    /// Publish the original tree and settle its native installation.
    ///
    /// # Safety
    /// Continue the original tree and context obligations on this processor.
    pub unsafe fn install(&mut self) -> Result<(), SwitchError> {
        unsafe { self.scope.local_mut()?.install() }
    }

    /// Withdraw the original tree, with native maintenance and readback.
    ///
    /// # Safety
    /// Users of the candidate tree must have left and remain excluded,
    /// except the accesses needed for the verified switch itself.
    /// Continue both trees and their mappings through actual settlement.
    pub unsafe fn restore(&mut self) -> Result<(), SwitchError> {
        if self.has_live_peer() || self.translations != 0 || self.has_pending_edit() {
            return Err(SwitchError::Current);
        }
        unsafe { self.scope.local_mut()?.restore() }
    }

    /// Reopen the original access after withdrawal, or cancel before any write.
    pub fn finish(&mut self, mode: M::Mode) -> Result<(), TableError<M::Error>> {
        if !self.scope.local().is_ok_and(Installation::is_transferable) {
            return Err(TableError::State);
        }
        self.release_exposure(mode, Exposure::Private)?;
        self.scope = Scope::Finished;
        Ok(())
    }

    fn release_exposure(
        &mut self,
        mode: M::Mode,
        next: Exposure,
    ) -> Result<(), TableError<M::Error>> {
        let previous = self.scope.local().map_err(|_| TableError::State)?.previous;
        self.tree
            .root
            .table
            .with_node(self.tree.root.id(), mode, |node, held| {
                let Node::Admitted(page) = node else {
                    return Err(TableError::State);
                };
                let Exposure::Root(borrowed) = page.exposure else {
                    return Err(TableError::State);
                };
                if borrowed.is_some_and(|branch| previous.root() != Some(branch.original)) {
                    return Err(TableError::Scope);
                }
                // Either the native write never started, or the original control
                // has completed maintenance and confirmed withdrawal. Detach the
                // inherited descriptor before reopening ordinary root operations.
                unsafe { page.thaw_root(held, borrowed, next) }?;
                for (word, mut bits) in self
                    .loans
                    .iter()
                    .flat_map(|p| p.0.iter().copied())
                    .enumerate()
                {
                    while bits != 0 {
                        let index = word * 64 + bits.trailing_zeros() as usize;
                        descriptor::encode(
                            private_entry(page, held, index).expect("retained prefix"),
                            0,
                        );
                        bits &= bits - 1;
                    }
                }
                if let Some(branch) = borrowed {
                    descriptor::encode(
                        private_entry(page, held, branch.index).expect("original retained branch"),
                        0,
                    );
                }
                Ok(())
            })
    }
}

native_fixture! {
    #[cfg(target_arch = "x86_64")]
    #[path = "../../../../../tests/memory/mmu/internal/shared_successor.rs"]
    mod verification;
}

native_fixture! {
    #[cfg(target_arch = "aarch64")]
    #[path = "../../../../../tests/memory/mmu/internal/boot_lower_scope.rs"]
    mod verification;
}
