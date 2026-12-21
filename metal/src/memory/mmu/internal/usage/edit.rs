//! Bounded base-page translation within an installed, exclusively owned tree.

use crate::model::{ByteLength, InternalAddress, InternalRange, PhysicalAddress, PhysicalRange};

use super::{
    LocalTableError, TableError, TableId, TablePage, Usage,
    path::{Path, Position},
};
use crate::memory::mmu::internal::{
    descriptor::{PAGE_BYTES, TABLE_ENTRIES},
    table::live_entry,
};
use crate::memory::mmu::treaty::{LeafAccess, Privilege};

use crate::memory::mmu::treaty::TableMaterial;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TranslationPhase {
    Prepared,
    Installing,
    Active,
    Protecting,
    Removing,
    Removed,
}

// Four contiguous base pages can require at most two leaf tables, hence
// four distinct table and material locks in this CPU profile.
pub(super) const LEAVES: usize = 4;

#[derive(Clone, Copy, Eq, PartialEq)]
enum ProtectionPhase {
    Breaking,
    Making,
}

pub struct Protection {
    target: LeafAccess,
    descriptors: [u64; LEAVES],
    phase: ProtectionPhase,
}

struct Leaf<M: TableMaterial> {
    position: Position<M>,
    slot: &'static M::Slot,
    index: usize,
    descriptor: u64,
    phase: TranslationPhase,
}

/// One original bounded native effect. All leaf claims are reserved before
/// acceptance. Their separate phases retain exact partial native effects.
#[must_use]
pub struct Translation<M: TableMaterial> {
    root: TableId,
    range: InternalRange,
    physical: PhysicalRange,
    access: LeafAccess,
    privilege: Privilege,
    leaves: [Option<Leaf<M>>; LEAVES],
    phase: TranslationPhase,
    protection: Option<Protection>,
}

impl<M: TableMaterial> Translation<M> {
    pub fn phase(&self) -> TranslationPhase {
        self.phase
    }

    pub fn physical(&self) -> PhysicalRange {
        self.physical
    }

    pub fn range(&self) -> InternalRange {
        self.range
    }

    pub fn access(&self) -> LeafAccess {
        self.access
    }

    pub fn privilege(&self) -> Privilege {
        self.privilege
    }

    /// Compute the complete target descriptor set before any joint
    /// admission writes. Existing claims already provide all edit capacity.
    pub fn prepare_protection(
        &self,
        target: LeafAccess,
    ) -> Result<Protection, TableError<M::Error>> {
        if self.phase != TranslationPhase::Active || self.protection.is_some() {
            return Err(TableError::State);
        }
        match (self.access, target) {
            (LeafAccess::ReadWrite, LeafAccess::ReadOnly)
            | (LeafAccess::ReadOnly, LeafAccess::ReadWrite) => {}
            (LeafAccess::ReadExecute, LeafAccess::ReadOnly)
            | (LeafAccess::ReadOnly, LeafAccess::ReadExecute) => {}
            _ => return Err(TableError::Scope),
        }
        let mut descriptors = [0; LEAVES];
        for (offset, leaf) in self.leaves.iter().enumerate() {
            let Some(leaf) = leaf else { continue };
            if leaf.phase != TranslationPhase::Active {
                return Err(TableError::State);
            }
            let physical = self
                .physical
                .start()
                .advance(ByteLength::new(offset as u64 * PAGE_BYTES))
                .ok_or(TableError::Layout)?;
            descriptors[offset] = leaf
                .position
                .store
                .format
                .normal_leaf(physical, self.privilege, target)
                .ok_or(TableError::Layout)?;
        }
        Ok(Protection {
            target,
            descriptors,
            phase: ProtectionPhase::Breaking,
        })
    }

    /// Commit only the plan computed for this exact original Translation
    /// under the same uninterrupted Nest protection. No PTE is written.
    pub fn begin_protection(&mut self, protection: Protection) {
        assert_eq!(self.phase, TranslationPhase::Active);
        assert!(self.protection.is_none());
        self.protection = Some(protection);
        self.phase = TranslationPhase::Protecting;
    }

    fn address(&self, index: usize) -> InternalAddress {
        self.range
            .start()
            .advance(ByteLength::new(index as u64 * PAGE_BYTES))
            .expect("original checked translation range")
    }
}

pub(super) fn claim<M: TableMaterial>(page: &TablePage<M>, index: usize) -> bool {
    page.claims[index / 64] & (1 << (index % 64)) != 0
}

fn set_claim<M: TableMaterial>(page: &mut TablePage<M>, index: usize, value: bool) {
    let bit = 1 << (index % 64);
    if value {
        page.claims[index / 64] |= bit;
    } else {
        page.claims[index / 64] &= !bit;
    }
}

impl<M: TableMaterial> Usage<'_, '_, M> {
    /// Prepare the complete contiguous base-page range. The original
    /// caller supplies all actual intermediate table paths before this
    /// operation. No descriptor or claim is changed if any check fails.
    pub fn prepare_translation(
        &mut self,
        address: InternalAddress,
        physical: PhysicalAddress,
        length: ByteLength,
        access: LeafAccess,
        mode: M::Mode,
    ) -> Result<Translation<M>, TableError<M::Error>> {
        self.prepare_leaf_range(address, physical, length, access, Privilege::Kernel, mode)
    }

    /// Reserve an explicit low User range on the installed Sv39 profile.
    /// This only claims native positions; it does not give
    /// access to a Cell or authorize installation of its actual pages.
    pub fn prepare_user_translation(
        &mut self,
        address: InternalAddress,
        physical: PhysicalAddress,
        length: ByteLength,
        access: LeafAccess,
        mode: M::Mode,
    ) -> Result<Translation<M>, TableError<M::Error>> {
        self.prepare_leaf_range(address, physical, length, access, Privilege::User, mode)
    }

    fn prepare_leaf_range(
        &mut self,
        address: InternalAddress,
        physical: PhysicalAddress,
        length: ByteLength,
        access: LeafAccess,
        privilege: Privilege,
        mode: M::Mode,
    ) -> Result<Translation<M>, TableError<M::Error>> {
        if !address.get().is_multiple_of(PAGE_BYTES)
            || !physical.get().is_multiple_of(PAGE_BYTES)
            || length.get() == 0
            || !length.get().is_multiple_of(PAGE_BYTES)
        {
            return Err(TableError::Layout);
        }
        let pages = length.get() / PAGE_BYTES;
        if pages > LEAVES as u64 {
            return Err(TableError::Exhausted);
        }
        let range = address.range(length).ok_or(TableError::Layout)?;
        if self.private_conflict(range).is_some() {
            return Err(TableError::Scope);
        }
        if privilege == Privilege::User && !self.tree.root.table.format.admits_user_range(range) {
            return Err(TableError::Scope);
        }
        let physical = physical.range(length).ok_or(TableError::Layout)?;
        let count = self
            .translations
            .checked_add(1)
            .ok_or(TableError::Exhausted)?;
        let mut leaves = [const { None }; LEAVES];
        for (offset, target) in leaves.iter_mut().take(pages as usize).enumerate() {
            let offset = ByteLength::new(offset as u64 * PAGE_BYTES);
            let address = range.start().advance(offset).expect("checked range");
            let physical = physical
                .start()
                .advance(offset)
                .expect("checked physical range");
            let Path::Leaf(position) = self.path(address, mode)? else {
                return Err(TableError::Scope);
            };
            let index = position
                .store
                .format
                .index(address, 0)
                .ok_or(TableError::Layout)?;
            assert!(index < TABLE_ENTRIES);
            let descriptor = position
                .store
                .format
                .normal_leaf(physical, privilege, access)
                .ok_or(TableError::Layout)?;
            *target = Some(Leaf {
                position,
                slot: position.store.material_slot(position.id)?,
                index,
                descriptor,
                phase: TranslationPhase::Prepared,
            });
        }

        let mut workspace = M::workspace::<4>();
        let mut plan = M::start_plan(&mut workspace);
        for leaf in leaves.iter().flatten() {
            M::include(&mut plan, &leaf.position.store.state)
                .expect("at most two original leaf tables");
            M::plan(leaf.slot, &mut plan);
        }
        M::acquire(plan, mode, |held| {
            // Recheck every actual claim under the same complete protection.
            for leaf in leaves.iter().flatten() {
                let position = leaf.position;
                let (state, mut cell) = M::together(leaf.slot, held, &position.store.state);
                position.store.check(state, position.id)?;
                let page = position.page(&mut state.node)?;
                let word = live_entry(page, &mut cell, leaf.index)?;
                if claim(page, leaf.index) || unsafe { word.read() } != 0 {
                    return Err(TableError::Occupied);
                }
            }
            // All checks have succeeded. No fallible claim or table allocation
            // follows. The same original protection covers the entire range.
            for leaf in leaves.iter().flatten() {
                let position = leaf.position;
                let (state, _) = M::together(leaf.slot, held, &position.store.state);
                let page = position.page(&mut state.node).expect("preflighted table");
                set_claim(page, leaf.index, true);
            }
            Ok::<(), TableError<M::Error>>(())
        })??;
        self.translations = count;
        Ok(Translation {
            root: self.tree.root.id(),
            range,
            physical,
            access,
            privilege,
            leaves,
            phase: TranslationPhase::Prepared,
            protection: None,
        })
    }

    fn check_translation(&self, translation: &Translation<M>) -> Result<(), TableError<M::Error>> {
        if self.has_pending_edit() {
            return Err(TableError::State);
        }
        if translation.root != self.tree.root.id() || self.installed().is_none() {
            return Err(TableError::Scope);
        }
        Ok(())
    }

    /// Advance one actual leaf. Active means every original leaf has
    /// completed its native synchronization, not just the current step.
    ///
    /// # Safety
    /// The actual owner has accepted the complete backing use, compatible
    /// Normal RAM attributes and rights. Keep the original material live
    /// until removal completes; no leaf is needed for execution continuity.
    /// A User translation exposes the actual backing to User instructions;
    /// the caller separately holds that exact range and User audience grant.
    pub unsafe fn install_translation(
        &mut self,
        translation: &mut Translation<M>,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        unsafe { self.install_leaf(translation, mode) }
    }

    /// Expose only the first complete register page through a non-executable
    /// User leaf. RISC-V PBMT zero preserves the platform I/O PMAs.
    ///
    /// # Safety
    /// The original owner authorizes this User to control the entire page,
    /// qualifies its PMAs, and retains exclusive ownership of the device,
    /// its reachable memory and independent stop until withdrawal and drain.
    /// Exclude all other register users and remote translations. After any
    /// attempted installation keep the translation through removal.
    pub unsafe fn install_user_registers(
        &mut self,
        translation: &mut Translation<M>,
        registers: &mut crate::memory::access::treaty::register::RegisterWindow<'_>,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        use crate::memory::mmu::internal::riscv64::format::Format;
        let window = registers.physical();
        if self.tree.root.table.format.profile::<Format>().is_none()
            || self.has_live_peer()
            || translation.privilege() != Privilege::User
            || translation.access() != LeafAccess::ReadWrite
            || translation.physical().length().get() != PAGE_BYTES
            || translation.physical().start() != window.start()
            || !window.covers(translation.physical())
        {
            return Err(TableError::Scope.into());
        }
        unsafe { self.install_leaf(translation, mode) }
    }

    unsafe fn install_leaf(
        &mut self,
        translation: &mut Translation<M>,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        self.check_translation(translation)?;
        match translation.phase {
            TranslationPhase::Prepared | TranslationPhase::Installing => {}
            TranslationPhase::Active => return Ok(()),
            _ => return Err(TableError::State.into()),
        }
        translation.phase = TranslationPhase::Installing;
        if unsafe { self.install_step(translation, mode) }? {
            translation.phase = TranslationPhase::Active;
        }
        Ok(())
    }

    unsafe fn install_step(
        &mut self,
        translation: &mut Translation<M>,
        mode: M::Mode,
    ) -> Result<bool, LocalTableError<M::Error>> {
        let offset = translation
            .leaves
            .iter()
            .position(|leaf| {
                leaf.as_ref()
                    .is_some_and(|leaf| leaf.phase != TranslationPhase::Active)
            })
            .expect("original unfinished leaf");
        let address = translation.address(offset);
        let leaf = translation.leaves[offset].as_mut().expect("original leaf");
        match leaf.phase {
            TranslationPhase::Prepared => {
                let position = leaf.position;
                position.store.with_node(position.id, mode, |node, held| {
                    let page = position.page(node)?;
                    let word = live_entry(page, held, leaf.index)?;
                    if !claim(page, leaf.index) || unsafe { word.read() } != 0 {
                        return Err(TableError::State);
                    }
                    leaf.phase = TranslationPhase::Installing;
                    unsafe { word.write(leaf.descriptor) };
                    for peer in self.peers.iter().flatten() {
                        peer.changed();
                    }
                    Ok(())
                })?;
            }
            TranslationPhase::Installing => {}
            _ => return Err(TableError::State.into()),
        }
        let local = self.scope.local_mut()?;
        unsafe {
            local.control.synchronize_leaf(
                local.next,
                address,
                translation.access == LeafAccess::ReadExecute,
            )
        }?;
        let position = leaf.position;
        position.store.with_node(position.id, mode, |node, held| {
            let page = position.page(node)?;
            let word = live_entry(page, held, leaf.index)?;
            let observed = unsafe { word.read() };
            if !claim(page, leaf.index)
                || !position
                    .store
                    .format
                    .matches_leaf(leaf.descriptor, observed)
            {
                return Err(TableError::State);
            }
            Ok(())
        })?;
        if self.peers.iter().flatten().any(|peer| !peer.synchronized()) {
            return Ok(false);
        }
        leaf.phase = TranslationPhase::Active;
        Ok(translation
            .leaves
            .iter()
            .flatten()
            .all(|leaf| leaf.phase == TranslationPhase::Active))
    }

    /// Break every original leaf before claiming any target Make. Claims
    /// and the original root stay retained even during the invalid gap.
    ///
    /// # Safety
    /// All independent users of the old revision have stopped and cannot
    /// enter during the change. Keep the original accepted physical access,
    /// native scope and all table storage until completion or removal.
    pub unsafe fn advance_protection(
        &mut self,
        translation: &mut Translation<M>,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        self.check_translation(translation)?;
        if translation.phase == TranslationPhase::Active && translation.protection.is_none() {
            return Ok(());
        }
        if translation.phase != TranslationPhase::Protecting {
            return Err(TableError::State.into());
        }
        let protection = translation.protection.as_ref().ok_or(TableError::State)?;
        if protection.phase == ProtectionPhase::Breaking {
            let offset = translation
                .leaves
                .iter()
                .position(|leaf| {
                    leaf.as_ref()
                        .is_some_and(|leaf| leaf.phase != TranslationPhase::Prepared)
                })
                .ok_or(TableError::State)?;
            let address = translation.address(offset);
            let leaf = translation.leaves[offset].as_mut().expect("original leaf");
            if !unsafe { self.break_leaf(leaf, address, mode) }? {
                return Ok(());
            }
            // The old descriptor cannot grant access any more. Keep the
            // exact same claim rather than releasing and reserving a hole.
            leaf.phase = TranslationPhase::Prepared;
            if translation
                .leaves
                .iter()
                .flatten()
                .all(|leaf| leaf.phase == TranslationPhase::Prepared)
            {
                let protection = translation.protection.as_mut().expect("original change");
                for (index, leaf) in translation.leaves.iter_mut().enumerate() {
                    if let Some(leaf) = leaf {
                        leaf.descriptor = protection.descriptors[index];
                    }
                }
                translation.access = protection.target;
                protection.phase = ProtectionPhase::Making;
            }
            return Ok(());
        }
        if unsafe { self.install_step(translation, mode) }? {
            translation.protection = None;
            translation.phase = TranslationPhase::Active;
        }
        Ok(())
    }

    // Both ordinary retirement and Protect Break settle the actual old
    // descriptor. Only retirement subsequently releases the original claim.
    unsafe fn break_leaf(
        &mut self,
        leaf: &mut Leaf<M>,
        address: InternalAddress,
        mode: M::Mode,
    ) -> Result<bool, LocalTableError<M::Error>> {
        let position = leaf.position;
        if matches!(
            leaf.phase,
            TranslationPhase::Installing | TranslationPhase::Active
        ) {
            position.store.with_node(position.id, mode, |node, held| {
                let page = position.page(node)?;
                let word = live_entry(page, held, leaf.index)?;
                let observed = unsafe { word.read() };
                if !claim(page, leaf.index)
                    || !position
                        .store
                        .format
                        .matches_leaf(leaf.descriptor, observed)
                {
                    return Err(TableError::State);
                }
                leaf.phase = TranslationPhase::Removing;
                unsafe { word.write(0) };
                for peer in self.peers.iter().flatten() {
                    peer.changed();
                }
                Ok(())
            })?;
        }
        if leaf.phase == TranslationPhase::Removing {
            let local = self.scope.local_mut()?;
            unsafe { local.control.synchronize_leaf(local.next, address, false) }?;
        } else if leaf.phase != TranslationPhase::Prepared {
            return Err(TableError::State.into());
        }
        position.store.with_node(position.id, mode, |node, held| {
            let page = position.page(node)?;
            let word = live_entry(page, held, leaf.index)?;
            if !claim(page, leaf.index) || unsafe { word.read() } != 0 {
                return Err(TableError::State);
            }
            Ok(())
        })?;
        if self.peers.iter().flatten().any(|peer| !peer.synchronized()) {
            return Ok(false);
        }
        Ok(true)
    }

    /// Advance one original leaf removal. A never-written leaf releases
    /// only its claim; a possibly visible leaf requires native retirement.
    /// The original range and accepted use survive until every leaf ends.
    ///
    /// # Safety
    /// The local owner excludes independent users of the whole range,
    /// apart from the original cached translations being retired. Retain
    /// the backing material and table storage until Removed.
    pub unsafe fn remove_translation(
        &mut self,
        translation: &mut Translation<M>,
        mode: M::Mode,
    ) -> Result<(), LocalTableError<M::Error>> {
        if translation.root != self.tree.root.id() {
            return Err(TableError::Scope.into());
        }
        if translation.phase == TranslationPhase::Removed {
            return Ok(());
        }
        self.check_translation(translation)?;
        let count = self.translations.checked_sub(1).ok_or(TableError::State)?;
        translation.phase = TranslationPhase::Removing;
        let offset = translation
            .leaves
            .iter()
            .rposition(|leaf| {
                leaf.as_ref()
                    .is_some_and(|leaf| leaf.phase != TranslationPhase::Removed)
            })
            .expect("original unfinished retirement");
        let address = translation.address(offset);
        let leaf = translation.leaves[offset].as_mut().expect("original leaf");
        let position = leaf.position;
        if !unsafe { self.break_leaf(leaf, address, mode) }? {
            return Ok(());
        }
        position.store.with_node(position.id, mode, |node, held| {
            let page = position.page(node)?;
            let word = live_entry(page, held, leaf.index)?;
            if !claim(page, leaf.index) || unsafe { word.read() } != 0 {
                return Err(TableError::State);
            }
            set_claim(page, leaf.index, false);
            Ok(())
        })?;
        leaf.phase = TranslationPhase::Removed;
        if translation
            .leaves
            .iter()
            .flatten()
            .all(|leaf| leaf.phase == TranslationPhase::Removed)
        {
            self.translations = count;
            translation.protection = None;
            translation.phase = TranslationPhase::Removed;
        }
        Ok(())
    }
}
