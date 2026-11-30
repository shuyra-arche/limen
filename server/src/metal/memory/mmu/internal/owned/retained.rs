//! A frozen CPU translation tree between exclusive native uses.

use super::{
    BorrowedBranch, Exposure, LocalRoot, LocalTableError, Node, Stage, TableError, TableId,
    TableMaterial, TableStore, TurnMode, descriptor, private_entry,
};
use crate::metal::memory::mmu::treaty::{LocalContext, SwitchError};
#[cfg(limen_cooperative)]
use crate::metal::memory::mmu::{
    internal::InternalFormat,
    internal::format::CLAIM_WORDS,
    table::retirement::{Retirement, TableProgress},
};
use limen_treaty::model::PhysicalAddress;

/// Linear ownership of a frozen tree with no outstanding installation.
/// The original TableStore retains every physical page. Dropping the handle
/// leaves that material retained.
#[must_use]
pub struct RetainedRoot<M: TableMaterial> {
    pub(super) table: &'static TableStore<M>,
    pub(super) id: TableId,
    #[cfg(limen_cooperative)]
    pub(super) available: [u64; CLAIM_WORDS],
}

impl<M: TableMaterial> RetainedRoot<M> {
    /// Identity of this original table allocation through transfer and withdrawal.
    pub fn id(&self) -> TableId {
        self.id
    }

    /// Freeze an initialized private root without selecting a processor.
    ///
    /// # Safety
    /// The caller owns the complete tree, its stable backing and descriptor
    /// interpretation. No processor, device, or independent editor may be
    /// using it. Preserve the tree and its reachable storage until release.
    pub unsafe fn prepare(
        table: &'static TableStore<M>,
        id: TableId,
        mode: TurnMode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        Self::freeze(table, id, mode, None, |_| Ok(())).map(|(root, ())| root)
    }

    pub(super) fn freeze<R>(
        table: &'static TableStore<M>,
        id: TableId,
        mode: TurnMode,
        borrowed: Option<BorrowedBranch>,
        qualify: impl FnOnce(PhysicalAddress) -> Result<R, SwitchError>,
    ) -> Result<(Self, R), LocalTableError<M::Error>> {
        if table.level + 1 != table.format.levels() {
            return Err(TableError::Layout.into());
        }
        #[cfg(limen_cooperative)]
        let mut available = [0u64; CLAIM_WORDS];
        let qualification = table.with_node(id, mode, |node, held| {
            let page = node.private()?;
            let qualification = match qualify(page.physical().start()) {
                Ok(value) => value,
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
            Ok(Ok(qualification))
        })??;
        Ok((
            Self {
                table,
                id,
                #[cfg(limen_cooperative)]
                available,
            },
            qualification,
        ))
    }

    /// Reserve a single use on the supplied native control, before the first
    /// write. Failure returns the same frozen root with no install claimed.
    ///
    /// # Safety
    /// The caller owns this processor's actual installation scope. Establish
    /// continuity of code, stack, handlers and all live data in both trees,
    /// and visibility of the table material on this processor.
    pub unsafe fn bind<'control, 'scope>(
        self,
        control: &'control mut LocalContext<'scope>,
        mode: TurnMode,
    ) -> Result<LocalRoot<'control, 'scope, M>, (Self, LocalTableError<M::Error>)> {
        unsafe { self.bind_control(control, mode) }.map_err(|(tree, _, error)| (tree, error))
    }

    /// Bind while retaining the original control position on rejection.
    /// The caller upholds the same continuity requirements as bind.
    pub(crate) unsafe fn bind_control<'control, 'scope>(
        self,
        control: &'control mut LocalContext<'scope>,
        mode: TurnMode,
    ) -> Result<
        LocalRoot<'control, 'scope, M>,
        (
            Self,
            &'control mut LocalContext<'scope>,
            LocalTableError<M::Error>,
        ),
    > {
        let Some(previous) = control.current() else {
            return Err((self, control, SwitchError::Unconfirmed.into()));
        };
        let next = self.table.with_node(self.id, mode, |node, _| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Root(None) {
                return Err(TableError::State);
            }
            Ok(unsafe { control.prepare_table(self.table.format, page.physical().start()) })
        });
        match next {
            Ok(Ok(next)) => Ok(LocalRoot::from_tree(self, control, previous, next)),
            Ok(Err(e)) => Err((self, control, e.into())),
            Err(e) => Err((self, control, e.into())),
        }
    }

    /// Close this unbound root to further installations and transfer its tree
    /// and prepaid return position to the original whole-tree retirement.
    #[cfg(limen_cooperative)]
    pub fn begin_retirement(
        self,
        mode: TurnMode,
    ) -> Result<RootRetirement<M>, (Self, TableError<M::Error>)> {
        let result = self.table.with_node(self.id, mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Root(None) {
                return Err(TableError::State);
            }
            // This linear owner can only exist before installation or after
            // the previous native use confirmed withdrawal and synchronization.
            unsafe { page.material.thaw(held) }.map_err(TableError::Material)?;
            page.exposure = Exposure::Retiring(self.id);
            Ok(())
        });
        match result {
            Ok(()) => Ok(RootRetirement(Some(Retirement::new(self.table, self.id)))),
            Err(e) => Err((self, e)),
        }
    }
}

#[cfg(limen_cooperative)]
#[must_use]
pub struct RootRetirement<M: TableMaterial>(Option<Retirement<M, InternalFormat>>);

#[cfg(limen_cooperative)]
impl<M: TableMaterial> RootRetirement<M> {
    /// Advance one original return. Completion is idempotent even after
    /// reuse of the original storage has started.
    pub fn advance(&mut self, mode: TurnMode) -> Result<TableProgress, TableError<M::Error>> {
        let Some(original) = self.0.as_mut() else {
            return Ok(TableProgress::Complete);
        };
        let progress = original.advance(mode)?;
        if progress == TableProgress::Complete {
            self.0 = None;
        }
        Ok(progress)
    }
}

impl<'control, 'scope, M: TableMaterial> LocalRoot<'control, 'scope, M> {
    /// Transfer a never-installed or fully withdrawn private tree. A live
    /// installation, pending write or borrowed predecessor stays with its
    /// original local owner. Failure returns that owner for retry/retirement.
    pub fn detach(self, mode: TurnMode) -> Result<RetainedRoot<M>, (Self, TableError<M::Error>)> {
        self.detach_control(mode).map(|(tree, _)| tree)
    }

    /// Recover both the withdrawn tree and its original processor control.
    pub(crate) fn detach_control(
        self,
        mode: TurnMode,
    ) -> Result<(RetainedRoot<M>, &'control mut LocalContext<'scope>), (Self, TableError<M::Error>)>
    {
        if !matches!(self.stage, Stage::Prepared | Stage::Restored) {
            return Err((self, TableError::State));
        }
        let transferable = self.table.with_node(self.id, mode, |node, _| match node {
            Node::Admitted(page) if page.exposure == Exposure::Root(None) => Ok(()),
            Node::Admitted(page) if matches!(page.exposure, Exposure::Root(Some(_))) => {
                Err(TableError::Scope)
            }
            _ => Err(TableError::State),
        });
        if let Err(error) = transferable {
            return Err((self, error));
        }
        Ok((
            RetainedRoot {
                table: self.table,
                id: self.id,
                #[cfg(limen_cooperative)]
                available: self.available,
            },
            self.control,
        ))
    }
}
