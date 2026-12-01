//! Retain the exact frozen tree across publication and withdrawal of one binding.
use super::{FrozenTree, Sv39};
use crate::metal::memory::mmu::{
    external::iommu::{Binding, Command, Context, Controller, Effect, Error},
    table::TableId,
    treaty::TableMaterial,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TreeUsePhase {
    Publishing(Command),
    Active,
    Withdrawing(Command),
    Withdrawn,
}

/// The source owner keeps this record in its original recovery position.
/// Losing the record leaves every table page retained.
#[must_use]
pub struct TreeUse<M: TableMaterial> {
    tree: FrozenTree<M>,
    binding: Binding,
    phase: TreeUsePhase,
}

impl<M: TableMaterial> FrozenTree<M> {
    /// # Safety
    /// Meet the native bind contract for the full requester group and domain.
    /// Keep this record available as the sole observer of its native commands.
    pub unsafe fn begin_binding(
        self,
        controller: &mut Controller<'_>,
        device: u32,
        pscid: u32,
    ) -> Result<TreeUse<M>, (Self, Error)> {
        if Sv39::from_profile(controller.profile()) != Ok(self.format()) {
            return Err((self, Error::Mode));
        }
        let context = Context {
            device,
            root: self.physical(),
            pscid,
        };
        match unsafe { controller.begin_bind(context) } {
            Ok(command) => {
                let Some(Effect::Bound(binding)) = controller.unsettled_effect() else {
                    unreachable!("accepted native bind retains its exact effect")
                };
                Ok(TreeUse {
                    tree: self,
                    binding,
                    phase: TreeUsePhase::Publishing(command),
                })
            }
            Err(error) => Err((self, error)),
        }
    }
}

impl<M: TableMaterial> TreeUse<M> {
    pub fn tree_id(&self) -> TableId {
        self.tree.id()
    }
    pub fn binding(&self) -> Binding {
        self.binding
    }
    pub fn phase(&self) -> TreeUsePhase {
        self.phase
    }

    /// Observe one original command. Busy and unconfirmed observations leave
    /// the original command and tree in this record for retry or handover.
    pub fn observe(&mut self, controller: &mut Controller<'_>) -> Result<TreeUsePhase, Error> {
        let (command, expected, next) = match self.phase {
            TreeUsePhase::Publishing(command) => {
                (command, Effect::Bound(self.binding), TreeUsePhase::Active)
            }
            TreeUsePhase::Withdrawing(command) => (
                command,
                Effect::Unbound(self.binding),
                TreeUsePhase::Withdrawn,
            ),
            settled => return Ok(settled),
        };
        if controller.unsettled_effect() != Some(expected)
            || controller.pending_command() != Some(command)
        {
            return Err(Error::Stale);
        }
        let effect = controller.observe(command)?;
        assert_eq!(effect, expected);
        self.phase = next;
        Ok(next)
    }

    /// # Safety
    /// Stop and drain the original requester and exclude conflicting directory
    /// changes, as required by the native unbind operation.
    pub unsafe fn begin_withdrawal(
        &mut self,
        controller: &mut Controller<'_>,
    ) -> Result<(), Error> {
        if self.phase != TreeUsePhase::Active {
            return Err(Error::Busy);
        }
        let command = unsafe { controller.begin_unbind(self.binding) }?;
        self.phase = TreeUsePhase::Withdrawing(command);
        Ok(())
    }

    /// Return the original frozen tree only after matching native withdrawal.
    /// Its owner still settles independent device and interconnect obligations.
    pub fn into_withdrawn_tree(self) -> Result<FrozenTree<M>, Self> {
        if self.phase == TreeUsePhase::Withdrawn {
            Ok(self.tree)
        } else {
            Err(self)
        }
    }
}
