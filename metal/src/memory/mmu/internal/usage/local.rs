//! Local dispatch between a permanent owner and a private successor.
//! A paused installation is still retained. It cannot be transferred or
//! returned until its exact predecessor is restored for the last time.
use super::{Exposure, Node, Phase, SwitchError, TableError, TableMaterial, Usage};
use crate::memory::mmu::internal::table::live_entry;
use crate::model::InternalAddress;

/// Original bitmap of borrowed native root slots. Only borrowers pay for it.
pub struct Prefixes(pub(super) [u64; super::super::format::CLAIM_WORDS]);
impl Prefixes {
    pub const fn new() -> Self {
        Self([0; super::super::format::CLAIM_WORDS])
    }
}
impl Default for Prefixes {
    fn default() -> Self {
        Self::new()
    }
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    pub fn retain_prefixes(&mut self, storage: &'static mut Prefixes) -> Result<(), SwitchError> {
        if self.loans.is_some()
            || self.scope.local()?.phase != Phase::Prepared
            || storage.0.iter().any(|word| *word != 0)
        {
            return Err(SwitchError::Scope);
        }
        self.loans = Some(storage);
        Ok(())
    }

    /// Borrow the entire frozen prefix containing this supervisor address.
    /// No address in it is available for private supply, even an empty leaf.
    ///
    /// # Safety
    /// The permanent lender owns this supervisor-only prefix and preserves
    /// its full reachability and permissions until the borrower retires.
    /// No independent editor, passenger or hardware walker of the target
    /// is admitted during construction.
    pub unsafe fn inherit(
        &mut self,
        lender: &Usage<'_, '_, M>,
        address: InternalAddress,
        mode: M::Mode,
    ) -> Result<(), TableError<M::Error>> {
        let local = self.scope.local().map_err(|_| TableError::State)?;
        let (_, current) = lender.installed().ok_or(TableError::State)?;
        let source = &lender.tree.root;
        let target = &self.tree.root;
        let format = target.table.format;
        if local.phase != Phase::Prepared
            || local.previous != current
            || lender.tree.layout.runtime.is_none()
            || source.table.format != format
            || lender.has_pending_edit()
            || source.id() == target.id()
        {
            return Err(TableError::Scope);
        }
        let loans = self.loans.as_deref_mut().ok_or(TableError::Exhausted)?;
        let index = format
            .index(address, target.table.level)
            .ok_or(TableError::Layout)?;
        let bit = 1 << (index % 64);
        if self.tree.layout.available[index / 64] & bit == 0 {
            return Err(TableError::Occupied);
        }
        let value = source.table.with_node(source.id(), mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if !matches!(page.exposure, Exposure::Root(_)) {
                return Err(TableError::State);
            }
            let value = unsafe { live_entry(page, held, index)?.read() };
            if value == 0 {
                return Err(TableError::Layout);
            }
            Ok(value)
        })?;
        target.table.with_node(target.id(), mode, |node, held| {
            let Node::Admitted(page) = node else {
                return Err(TableError::State);
            };
            if page.exposure != Exposure::Root(None) {
                return Err(TableError::State);
            }
            let entry = live_entry(page, held, index)?;
            if unsafe { entry.read() } != 0 {
                return Err(TableError::Occupied);
            }
            unsafe { entry.write(value) };
            self.tree.layout.available[index / 64] &= !bit;
            loans.0[index / 64] |= bit;
            Ok(())
        })
    }

    /// Convert a confirmed pause into the final return, without installing
    /// the departing root again. Both the retained controls and actual
    /// processor readback must still identify the exact predecessor.
    ///
    /// # Safety
    /// All target users and independent editors have departed permanently.
    /// Keep the original control and supervisor paths exclusive through this
    /// decision. Continue owning the tree until retirement actually completes.
    pub unsafe fn finish_pause(&mut self) -> Result<(), SwitchError> {
        if self.has_live_peer() || self.has_pending_edit() || self.has_translations() {
            return Err(SwitchError::Scope);
        }
        let local = self.scope.local_mut()?;
        if local.phase != Phase::Paused {
            return Err(SwitchError::Current);
        }
        if local.control.current() != Some(local.previous) || !local.previous.is_current() {
            return Err(SwitchError::Unconfirmed);
        }
        local.phase = Phase::Restored;
        Ok(())
    }

    /// # Safety
    /// The sole local dispatcher has left the target. Both trees preserve
    /// this stack, trap state, code and data until a confirmed return.
    pub unsafe fn pause(&mut self) -> Result<(), SwitchError> {
        if self.has_live_peer() || self.has_pending_edit() || self.has_translations() {
            return Err(SwitchError::Scope);
        }
        let local = self.scope.local_mut()?;
        if !matches!(local.phase, Phase::Installed | Phase::Pausing) {
            return Err(SwitchError::Current);
        }
        local.phase = Phase::Pausing;
        unsafe { local.switch(local.next, local.previous) }?;
        local.phase = Phase::Paused;
        Ok(())
    }

    /// # Safety
    /// Retain the original exclusive local control, mappings and owners
    /// through both directions, including any unconfirmed effect.
    pub unsafe fn resume(&mut self) -> Result<(), SwitchError> {
        let local = self.scope.local_mut()?;
        if !matches!(local.phase, Phase::Paused | Phase::Resuming) {
            return Err(SwitchError::Current);
        }
        local.phase = Phase::Resuming;
        unsafe { local.switch(local.previous, local.next) }?;
        local.phase = Phase::Installed;
        Ok(())
    }
}
