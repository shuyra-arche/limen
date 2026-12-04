//! The exclusive native control retained by one processor across tree handoffs.
use super::{
    LocalContext, LocalTableError, QualifiedRoot, Stage, TableError, TableMaterial, TurnMode, Usage,
};
use crate::metal::memory::mmu::treaty::Context;

enum Position<M: TableMaterial> {
    Unbound(&'static mut LocalContext<'static>, Option<QualifiedRoot<M>>),
    Binding(&'static mut LocalContext<'static>, QualifiedRoot<M>),
    Bound(Usage<'static, 'static, M>),
}

/// The original processor-local MMU control retained across tree handoffs.
pub struct Control<M: TableMaterial> {
    // Taken only while transferring the two original linear owners by value.
    position: Option<Position<M>>,
    #[cfg(all(limen_target, target_arch = "x86_64"))]
    firmware: Option<(core::ptr::NonNull<u64>, usize)>,
}

impl<M: TableMaterial> Control<M> {
    pub(crate) fn new(control: &'static mut LocalContext<'static>) -> Self {
        Self {
            position: Some(Position::Unbound(control, None)),
            #[cfg(all(limen_target, target_arch = "x86_64"))]
            firmware: None,
        }
    }

    /// Retain a supervisor firmware subtree across installations of an owned tree.
    ///
    /// # Safety
    /// The page is the identity-mapped original CR3 page. The selected subtree
    /// and its effective attributes keep code, stacks, exception handlers and
    /// working data accessible through every switch. The platform keeps them
    /// stable until the final withdrawal, including any unconfirmed switch.
    #[cfg(all(limen_target, target_arch = "x86_64"))]
    pub unsafe fn with_firmware_branch(
        control: &'static mut LocalContext<'static>,
        page: core::ptr::NonNull<u64>,
        index: usize,
    ) -> Self {
        Self {
            firmware: Some((page, index)),
            ..Self::new(control)
        }
    }

    pub(crate) fn idle_context(&self) -> Option<Context> {
        match self.position.as_ref()? {
            Position::Unbound(control, None) => control.current(),
            _ => None,
        }
    }

    pub(crate) fn receive(&mut self, tree: QualifiedRoot<M>) {
        let Some(Position::Unbound(_, slot @ None)) = &mut self.position else {
            unreachable!("tree received on idle processor")
        };
        *slot = Some(tree);
    }

    pub(crate) fn installed(&self) -> Option<&Usage<'static, 'static, M>> {
        match self.position.as_ref()? {
            Position::Bound(root) if root.stage == Stage::Installed => Some(root),
            _ => None,
        }
    }

    pub(crate) fn installed_mut(&mut self) -> Option<&mut Usage<'static, 'static, M>> {
        match self.position.as_mut()? {
            Position::Bound(root) if root.stage == Stage::Installed => Some(root),
            _ => None,
        }
    }

    pub(crate) fn root_id(&self) -> Option<crate::metal::memory::mmu::table::TableId> {
        match self.position.as_ref()? {
            Position::Unbound(_, root) => root.as_ref().map(QualifiedRoot::id),
            Position::Binding(_, root) => Some(root.id()),
            Position::Bound(usage) => usage.root_id(),
        }
    }

    /// Claim the next original step while the owner's admission gates are
    /// protected. No table lock or native operation is entered here. A claimed
    /// step remains in this resident control if its execution must be retried.
    pub(crate) fn claim_step(&mut self, open: bool) {
        match self.position.as_mut().expect("resident processor control") {
            Position::Unbound(_, Some(_)) if open => {
                let Some(Position::Unbound(control, Some(tree))) = self.position.take() else {
                    unreachable!("claimed processor tree")
                };
                self.position = Some(Position::Binding(control, tree));
            }
            Position::Bound(root) => match root.stage {
                #[cfg(all(limen_target, target_arch = "x86_64"))]
                Stage::AwaitingPredecessor => {
                    root.stage = if open {
                        Stage::BorrowingPredecessor
                    } else {
                        Stage::Prepared
                    };
                }
                Stage::Prepared if open => root.stage = Stage::Installing,
                Stage::Installed if !open => root.stage = Stage::Restoring,
                _ => (),
            },
            _ => (),
        }
    }

    /// Take the settled original tree inside its receiving owner's commit.
    pub(crate) fn take_tree(&mut self) -> QualifiedRoot<M> {
        let Some(Position::Unbound(_, tree)) = &mut self.position else {
            unreachable!("unsettled processor control")
        };
        tree.take().expect("original withdrawn tree")
    }

    /// Drive one previously claimed local operation. Unclaimed preparation
    /// can be returned; an accepted install must finish on its original control.
    /// True means the tree is safe to hand back; it stays here until taken.
    ///
    /// # Safety
    /// The owner guarantees the continuity required by Usage::install and
    /// has excluded all users before authorizing withdrawal.
    #[inline(never)]
    pub(crate) unsafe fn advance(
        &mut self,
        mode: TurnMode,
    ) -> Result<bool, LocalTableError<M::Error>> {
        match self.position.as_mut().expect("resident processor control") {
            Position::Unbound(_, _) => return Ok(true),
            Position::Binding(_, _) => {
                let Some(Position::Binding(control, tree)) = self.position.take() else {
                    unreachable!("claimed processor tree")
                };
                self.position = Some(match unsafe { tree.bind_control(control, mode) } {
                    #[cfg(all(limen_target, target_arch = "x86_64"))]
                    Ok(mut root) if self.firmware.is_some() => {
                        root.stage = Stage::AwaitingPredecessor;
                        Position::Bound(root)
                    }
                    Ok(root) => Position::Bound(root),
                    Err((tree, control, err)) => {
                        self.position = Some(Position::Unbound(control, Some(tree)));
                        return Err(err);
                    }
                });
            }
            Position::Bound(root) => match root.stage {
                #[cfg(all(limen_target, target_arch = "x86_64"))]
                Stage::BorrowingPredecessor => {
                    let (page, index) = self.firmware.expect("original firmware branch");
                    unsafe { root.borrow_predecessor(page, index, mode) }?;
                    // Installing this privately prepared tree needs a new claim.
                    root.stage = Stage::Prepared;
                }
                Stage::Installing => unsafe { root.install() }?,
                Stage::Installed => (),
                Stage::Restoring => unsafe { root.restore() }?,
                Stage::Prepared | Stage::Restored => {
                    #[cfg(all(limen_target, target_arch = "x86_64"))]
                    if self.firmware.is_some() {
                        root.release_predecessor(mode)?;
                    }
                    let Some(Position::Bound(root)) = self.position.take() else {
                        unreachable!()
                    };
                    self.position = Some(match root.detach_control(mode) {
                        Ok((tree, control)) => Position::Unbound(control, Some(tree)),
                        Err((root, err)) => {
                            self.position = Some(Position::Bound(root));
                            return Err(err.into());
                        }
                    });
                    return Ok(true);
                }
                _ => return Err(TableError::State.into()),
            },
        }
        Ok(false)
    }
}
