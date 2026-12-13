//! A frozen CPU translation tree between exclusive native uses.

use super::{
    BorrowedBranch, Exposure, LocalTableError, Node, Scope, TableError, TableId, TableMaterial,
    TableStore, Usage, descriptor, private_entry,
};
use crate::memory::mmu::internal::{InternalFormat, format::CLAIM_WORDS};
use crate::memory::mmu::{
    table::Root,
    treaty::{Context, LocalContext, SwitchError},
};
use crate::model::PhysicalAddress;

/// Linear ownership of a frozen tree with no outstanding installation.
/// The original TableStore retains every physical page. Dropping the handle
/// leaves that material retained.
#[must_use]
pub struct QualifiedRoot<M: TableMaterial> {
    pub(super) root: Root<M, InternalFormat>,
    pub(super) layout: Layout,
}

pub(super) struct Layout {
    pub(super) runtime: Option<&'static crate::memory::mmu::internal::layout::Plan<'static>>,
    pub(super) available: [u64; CLAIM_WORDS],
}

impl<M: TableMaterial> QualifiedRoot<M> {
    /// Identity of this original table allocation through transfer and withdrawal.
    pub fn id(&self) -> TableId {
        self.root.id()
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
        mode: M::Mode,
    ) -> Result<Self, LocalTableError<M::Error>> {
        Self::freeze(table, id, mode, None, |_| Ok(())).map(|(root, ())| root)
    }

    pub(super) fn freeze<R>(
        table: &'static TableStore<M>,
        id: TableId,
        mode: M::Mode,
        borrowed: Option<BorrowedBranch>,
        qualify: impl FnOnce(PhysicalAddress) -> Result<R, SwitchError>,
    ) -> Result<(Self, R), LocalTableError<M::Error>> {
        let mut available = [0u64; CLAIM_WORDS];
        let (root, qualification) = Root::freeze::<_, LocalTableError<M::Error>>(
            table,
            id,
            table.format.levels(),
            mode,
            |page, held| {
                let qualification = qualify(page.physical().start())?;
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
                        return Err(TableError::Occupied.into());
                    }
                    descriptor::encode(entry, branch.descriptor);
                }
                if let Err(error) = page.freeze_root(held, borrowed) {
                    if let Some(branch) = borrowed {
                        descriptor::encode(
                            private_entry(page, held, branch.index)
                                .expect("unchanged private root"),
                            0,
                        );
                    }
                    return Err(error.into());
                }
                Ok(qualification)
            },
        )?;
        Ok((
            Self {
                root,
                layout: Layout {
                    available,
                    runtime: None,
                },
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
        mode: M::Mode,
    ) -> Result<Usage<'control, 'scope, M>, (Self, LocalTableError<M::Error>)> {
        unsafe { self.bind_control(control, mode) }.map_err(|(tree, _, error)| (tree, error))
    }

    /// Prepare an owned target using the control of a confirmed predecessor
    /// without returning its original tree or releasing its local use.
    ///
    /// # Safety
    /// Uphold the continuity and exclusive processor requirements of bind.
    /// While the target can have native effects, keep its original Usage and
    /// both trees live. Restore the predecessor before resuming ordinary work
    /// in it. An unconfirmed switch is neither withdrawal nor tree retirement.
    pub unsafe fn bind_over<'local, 'scope>(
        self,
        predecessor: &'local mut Usage<'_, 'scope, M>,
        mode: M::Mode,
    ) -> Result<Usage<'local, 'scope, M>, (Self, LocalTableError<M::Error>)> {
        // This form carries no inherited branch. A retained branch needs
        // the native loan path and cannot be silently dropped on rebinding.
        if predecessor.tree.root.table.format != self.root.table.format
            || predecessor.has_pending_edit()
            || predecessor.tree.root.id() == self.root.id()
        {
            return Err((self, SwitchError::Scope.into()));
        }
        let local = match predecessor.scope.local_mut() {
            Ok(local) if local.confirmed().is_some() && local.inherited.is_none() => local,
            _ => return Err((self, SwitchError::Current.into())),
        };
        self.bind_selected(
            &mut *local.control,
            mode,
            LocalContext::prepare_owned_successor,
        )
        .map_err(|(tree, _, error)| (tree, error))
    }

    /// Bind while retaining the original control position on rejection.
    /// The caller upholds the same continuity requirements as bind.
    pub(crate) unsafe fn bind_control<'control, 'scope>(
        self,
        control: &'control mut LocalContext<'scope>,
        mode: M::Mode,
    ) -> Result<
        Usage<'control, 'scope, M>,
        (
            Self,
            &'control mut LocalContext<'scope>,
            LocalTableError<M::Error>,
        ),
    > {
        self.bind_selected(control, mode, |control, format, physical| unsafe {
            control.prepare_table(format, physical)
        })
    }

    pub(super) fn bind_selected<'control, 'scope>(
        self,
        control: &'control mut LocalContext<'scope>,
        mode: M::Mode,
        prepare: impl FnOnce(
            &LocalContext<'scope>,
            InternalFormat,
            PhysicalAddress,
        ) -> Result<Context, SwitchError>,
    ) -> Result<
        Usage<'control, 'scope, M>,
        (
            Self,
            &'control mut LocalContext<'scope>,
            LocalTableError<M::Error>,
        ),
    > {
        let Some(previous) = control.current() else {
            return Err((self, control, SwitchError::Unconfirmed.into()));
        };
        let next = self.root.table.with_node(self.root.id(), mode, |node, _| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Root(None) {
                return Err(TableError::State);
            }
            Ok(prepare(
                control,
                self.root.table.format,
                page.physical().start(),
            ))
        });
        match next {
            Ok(Ok(next)) => Ok(Usage::from_tree(self, control, previous, next)),
            Ok(Err(e)) => Err((self, control, e.into())),
            Err(e) => Err((self, control, e.into())),
        }
    }

    /// Close this unbound root to further installations and transfer its tree
    /// and prepaid return position to the original whole-tree retirement.
    pub fn begin_retirement(
        self,
        mode: M::Mode,
    ) -> Result<RootRetirement<M>, (Self, TableError<M::Error>)> {
        let Self { root, layout } = self;
        unsafe { root.retire_original(None, mode) }
            .map_err(|(root, error)| (Self { root, layout }, error))
    }
}

pub type RootRetirement<M> = crate::memory::mmu::table::Retirement<M, InternalFormat>;

impl<'control, 'scope, M: TableMaterial> Usage<'control, 'scope, M> {
    /// Transfer a never-installed or fully withdrawn private tree. A live
    /// installation, pending write or borrowed predecessor stays with its
    /// original local owner. Failure returns that owner for retry/retirement.
    pub fn detach(self, mode: M::Mode) -> Result<QualifiedRoot<M>, (Self, TableError<M::Error>)> {
        self.detach_control(mode).map(|(tree, _)| tree)
    }

    /// Recover both the withdrawn tree and its original processor control.
    pub(crate) fn detach_control(
        self,
        mode: M::Mode,
    ) -> Result<(QualifiedRoot<M>, &'control mut LocalContext<'scope>), (Self, TableError<M::Error>)>
    {
        if !self
            .scope
            .local()
            .is_ok_and(|local| local.is_transferable())
        {
            return Err((self, TableError::State));
        }
        if self.loans.is_some() {
            return Err((self, TableError::Scope));
        }
        let transferable = self
            .tree
            .root
            .table
            .with_node(self.tree.root.id(), mode, |node, _| match node {
                Node::Admitted(page) if page.exposure == Exposure::Root(None) => Ok(()),
                Node::Admitted(page) if matches!(page.exposure, Exposure::Root(Some(_))) => {
                    Err(TableError::Scope)
                }
                _ => Err(TableError::State),
            });
        if let Err(error) = transferable {
            return Err((self, error));
        }
        let Scope::Local(local) = self.scope else {
            unreachable!("transferable local use")
        };
        Ok((self.tree, local.control))
    }
}
