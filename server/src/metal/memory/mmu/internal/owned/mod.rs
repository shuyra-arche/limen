//! Retain an owned tree through its original local native root installation.

use super::{
    InternalFormat, OwnedTable as TableStore, descriptor,
    format::BorrowedBranch,
    table::{TablePage, private_entry},
};
#[cfg(limen_cooperative)]
use crate::metal::memory::mmu::table::retirement::{self, TableProgress};
use crate::metal::memory::mmu::table::{self, Node, TableError, TableId};

type Exposure = table::Exposure<Option<BorrowedBranch>>;
use crate::metal::{
    memory::mmu::treaty::{Context, LocalContext, SwitchError},
    sync::treaty::TurnMode,
};
#[cfg(limen_cooperative)]
use limen_treaty::model::{InternalAddress, InternalRange};

#[cfg(limen_cooperative)]
mod path;
#[cfg(limen_cooperative)]
mod prune;
#[cfg(limen_cooperative)]
mod supply;
#[cfg(limen_cooperative)]
mod translation;
#[cfg(limen_cooperative)]
pub use translation::{LocalTranslation, TranslationPhase};

use crate::metal::memory::mmu::treaty::TableMaterial;

/// Failures from the original local root or its retained table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LocalTableError<Material> {
    Table(TableError<Material>),
    Switch(SwitchError),
}

impl<Material> From<TableError<Material>> for LocalTableError<Material> {
    fn from(error: TableError<Material>) -> Self {
        Self::Table(error)
    }
}

impl<Material> From<SwitchError> for LocalTableError<Material> {
    fn from(error: SwitchError) -> Self {
        Self::Switch(error)
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Stage {
    Prepared,
    Installing,
    Installed,
    Restoring,
    Restored,
    Finished,
    #[cfg(limen_cooperative)]
    Retiring,
    #[cfg(limen_cooperative)]
    Retired,
}

/// The original owned root and its exclusive Processor control scope.
/// Dropping the handle leaves the table retained.
#[must_use]
pub struct LocalRoot<'control, 'scope, M: TableMaterial> {
    table: &'static TableStore<M>,
    id: TableId,
    control: &'control mut LocalContext<'scope>,
    previous: Context,
    next: Context,
    stage: Stage,
    #[cfg(limen_cooperative)]
    available: [u64; super::format::CLAIM_WORDS],
    #[cfg(limen_cooperative)]
    translations: usize,
    #[cfg(limen_cooperative)]
    supply: Option<supply::Pending<M>>,
    #[cfg(limen_cooperative)]
    pruning: Option<prune::Pruning<M>>,
    #[cfg(limen_cooperative)]
    retirement: retirement::Retirement<M, InternalFormat>,
}

impl<'control, 'scope, M: TableMaterial> LocalRoot<'control, 'scope, M> {
    /// Retain the original owned tree before publishing its native address.
    ///
    /// # Safety
    /// The caller keeps the original working mappings of every table page,
    /// the original context and all affected leaves valid. This processor
    /// exclusively owns the local installation and no other processor or
    /// device walks this tree. The actual mappings preserve code, stacks,
    /// handlers, tables and live data across both switches; executable and
    /// writable image ranges must retain their distinct permissions.
    pub unsafe fn prepare(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        mode: TurnMode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        unsafe { Self::retain(table, id, control, mode, None) }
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
    #[cfg(target_arch = "x86_64")]
    pub unsafe fn prepare_shared(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        original: core::ptr::NonNull<u64>,
        index: usize,
        mode: TurnMode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        let previous = control.current().ok_or(SwitchError::Unconfirmed)?;
        let root = previous.root().ok_or(TableError::Scope)?;
        let descriptor = unsafe { control.original_branch(original, index) }?;
        let borrowed = BorrowedBranch {
            original: root,
            index,
            descriptor,
        };
        unsafe { Self::retain(table, id, control, mode, Some(borrowed)) }
    }

    unsafe fn retain(
        table: &'static TableStore<M>,
        id: TableId,
        control: &'control mut LocalContext<'scope>,
        mode: TurnMode,
        borrowed: Option<BorrowedBranch>,
    ) -> Result<Self, LocalTableError<M::Error>> {
        let previous = control.current().ok_or(SwitchError::Unconfirmed)?;
        if table.level + 1 != table.format.levels() {
            return Err(TableError::Layout.into());
        }
        #[cfg(limen_cooperative)]
        let mut available = [0u64; super::format::CLAIM_WORDS];
        let next = table.with_node(id, mode, |node, held| {
            let page = node.private()?;
            let next = match unsafe { control.prepare_table(table.format, page.physical().start()) }
            {
                Ok(next) => next,
                Err(error) => return Ok(Err(error)),
            };
            #[cfg(limen_cooperative)]
            {
                let bytes = page.material.bytes(held).map_err(TableError::Material)?;
                let entries = descriptor::entries(bytes).ok_or(TableError::Layout)?;
                for (index, entry) in entries.iter().enumerate() {
                    if borrowed.is_none_or(|branch| branch.index != index)
                        && unsafe { descriptor::decode(entry) } == 0
                    {
                        available[index / 64] |= 1 << (index % 64);
                    }
                }
            }
            if let Some(branch) = borrowed {
                if previous.root() != Some(branch.original) {
                    return Err(TableError::Scope);
                }
                let entry = private_entry(page, held, branch.index)?;
                if unsafe { descriptor::decode(entry) } != 0 {
                    return Err(TableError::Occupied);
                }
                descriptor::encode(entry, branch.descriptor);
            }
            if let Err(error) = page.material.freeze(held) {
                if let Some(branch) = borrowed {
                    descriptor::encode(
                        private_entry(page, held, branch.index).expect("unchanged private root"),
                        0,
                    );
                }
                return Err(TableError::Material(error));
            }
            page.exposure = Exposure::Root(borrowed);
            Ok(Ok(next))
        })??;
        Ok(LocalRoot {
            table,
            id,
            control,
            previous,
            next,
            stage: Stage::Prepared,
            #[cfg(limen_cooperative)]
            available,
            #[cfg(limen_cooperative)]
            translations: 0,
            #[cfg(limen_cooperative)]
            supply: None,
            #[cfg(limen_cooperative)]
            pruning: None,
            #[cfg(limen_cooperative)]
            retirement: retirement::Retirement::new(table, id),
        })
    }
}

impl<M: TableMaterial> LocalRoot<'_, '_, M> {
    /// Evidence from this original installed and retained root.
    #[cfg(limen_cooperative)]
    pub(crate) fn installed(&self) -> Option<(TableId, Context)> {
        (self.stage == Stage::Installed
            && self.control.current() == Some(self.next)
            && self.next.is_current())
        .then_some((self.id, self.next))
    }

    #[cfg(limen_cooperative)]
    pub(crate) fn has_translations(&self) -> bool {
        self.translations != 0
    }

    /// Admit an original vacant layout range or an exactly checked vacant
    /// interval of one already owned leaf table. Borrowed firmware paths
    /// never qualify. The exclusive LocalRoot owner preserves the layout
    /// check until the Nest commits its address reservation.
    #[cfg(limen_cooperative)]
    pub(crate) fn admits_span(
        &self,
        range: InternalRange,
        mode: TurnMode,
    ) -> Result<bool, TableError<M::Error>> {
        if self.installed().is_none() || self.has_pending_edit() {
            return Ok(false);
        }
        let first = range.start();
        let last = InternalAddress::new(range.end().get() - 1);
        let level = self.table.level;
        let format = self.table.format;
        if !format.is_canonical_range(range) {
            return Ok(false);
        }
        let indices = (format.index(first, level), format.index(last, level));
        let (Some(start), Some(end)) = indices else {
            return Ok(false);
        };
        if start <= end
            && end < descriptor::TABLE_ENTRIES
            && (start..=end).all(|index| self.available[index / 64] & (1 << (index % 64)) != 0)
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
    #[cfg(limen_cooperative)]
    pub unsafe fn advance_retirement(
        &mut self,
        mode: TurnMode,
    ) -> Result<TableProgress, LocalTableError<M::Error>> {
        if self.has_pending_supply() {
            unsafe { self.advance_supply(mode) }?;
            return Ok(TableProgress::Pending);
        }
        if self.has_pending_prune() {
            unsafe { self.advance_prune(mode) }?;
            return Ok(TableProgress::Pending);
        }
        match self.stage {
            Stage::Installed | Stage::Restoring => {
                unsafe { self.restore() }?;
            }
            Stage::Restored => {
                self.release_exposure(mode, Exposure::Retiring(self.id))?;
                self.stage = Stage::Retiring;
            }
            Stage::Retiring => {
                if self.retirement.advance(mode)? == TableProgress::Complete {
                    self.stage = Stage::Retired;
                    return Ok(TableProgress::Complete);
                }
            }
            Stage::Retired => return Ok(TableProgress::Complete),
            _ => return Err(TableError::State.into()),
        }
        Ok(TableProgress::Pending)
    }

    /// Publish the original tree and settle its native installation.
    ///
    /// # Safety
    /// Continue the original tree and context obligations on this processor.
    pub unsafe fn install(&mut self) -> Result<(), SwitchError> {
        match self.stage {
            Stage::Prepared | Stage::Installing => {
                self.stage = Stage::Installing;
                unsafe { self.switch(self.previous, self.next) }?;
                self.stage = Stage::Installed;
                Ok(())
            }
            _ => Err(SwitchError::Current),
        }
    }

    /// Withdraw the original tree, with native maintenance and readback.
    ///
    /// # Safety
    /// Users of the candidate tree must have left and remain excluded,
    /// except the accesses needed for the verified switch itself.
    /// Continue both trees and their mappings through actual settlement.
    pub unsafe fn restore(&mut self) -> Result<(), SwitchError> {
        #[cfg(limen_cooperative)]
        if self.translations != 0 || self.has_pending_edit() {
            return Err(SwitchError::Current);
        }
        match self.stage {
            Stage::Installed | Stage::Restoring => {
                self.stage = Stage::Restoring;
                unsafe { self.switch(self.next, self.previous) }?;
                self.stage = Stage::Restored;
                Ok(())
            }
            _ => Err(SwitchError::Current),
        }
    }

    unsafe fn switch(&mut self, from: Context, to: Context) -> Result<(), SwitchError> {
        let installed = match self.control.pending() {
            Some(pair) if pair == (from, to) => unsafe { self.control.retry() }?,
            Some(_) => return Err(SwitchError::Unconfirmed),
            None => unsafe { self.control.install(from, to) }?,
        };
        if installed.previous() != from || installed.installed() != to {
            return Err(SwitchError::Unconfirmed);
        }
        Ok(())
    }

    /// Reopen the original access after withdrawal, or cancel before any write.
    pub fn finish(&mut self, mode: TurnMode) -> Result<(), TableError<M::Error>> {
        if !matches!(self.stage, Stage::Prepared | Stage::Restored) {
            return Err(TableError::State);
        }
        self.release_exposure(mode, Exposure::Private)?;
        self.stage = Stage::Finished;
        Ok(())
    }

    fn release_exposure(
        &mut self,
        mode: TurnMode,
        next: Exposure,
    ) -> Result<(), TableError<M::Error>> {
        self.table.with_node(self.id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            let Exposure::Root(borrowed) = page.exposure else {
                return Err(TableError::State);
            };
            if borrowed.is_some_and(|branch| self.previous.root() != Some(branch.original)) {
                return Err(TableError::Scope);
            }
            // Either the native write never started, or the original control
            // has completed maintenance and confirmed withdrawal. Detach the
            // inherited descriptor before reopening ordinary root operations.
            unsafe { page.material.thaw(held) }.map_err(TableError::Material)?;
            if let Some(branch) = borrowed {
                descriptor::encode(
                    private_entry(page, held, branch.index).expect("original retained branch"),
                    0,
                );
            }
            page.exposure = next;
            Ok(())
        })
    }
}
