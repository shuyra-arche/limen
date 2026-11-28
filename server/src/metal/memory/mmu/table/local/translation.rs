//! Bounded base-page translation within an installed, exclusively owned tree.

use limen_treaty::model::{
    ByteLength, InternalAddress, InternalRange, PhysicalAddress, PhysicalRange,
};

use super::{
    LocalRoot, TableError, TableId, TablePage,
    path::{Path, Position, coordinate},
};
use crate::basis::cell::CellSlot;
use crate::metal::{
    memory::mmu::{
        table::{ENTRIES, TableFormat},
        treaty::{LeafAccess, Memory},
    },
    sync::treaty::{TurnMode, TurnWorkspace},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TranslationPhase {
    Prepared,
    Installing,
    Active,
    Protecting,
    Removing,
    Removed,
}

const PAGE: u64 = 4096;
// Four contiguous base pages can require at most two leaf tables, hence
// four distinct TableStore/Cell Turns. This is a fixed first profile.
pub(super) const LEAVES: usize = 4;

#[derive(Clone, Copy, Eq, PartialEq)]
enum ProtectionPhase {
    Breaking,
    Making,
}

pub(crate) struct Protection {
    target: LeafAccess,
    descriptors: [u64; LEAVES],
    phase: ProtectionPhase,
}

struct Leaf {
    position: Position,
    slot: &'static CellSlot,
    index: usize,
    descriptor: u64,
    phase: TranslationPhase,
}

/// One original bounded native effect. All leaf claims are reserved before
/// acceptance. Their separate phases retain exact partial native effects.
#[must_use]
pub struct LocalTranslation {
    root: TableId,
    range: InternalRange,
    physical: PhysicalRange,
    access: LeafAccess,
    leaves: [Option<Leaf>; LEAVES],
    phase: TranslationPhase,
    protection: Option<Protection>,
}

impl LocalTranslation {
    pub fn phase(&self) -> TranslationPhase {
        self.phase
    }

    pub(crate) fn physical(&self) -> PhysicalRange {
        self.physical
    }

    pub(crate) fn range(&self) -> InternalRange {
        self.range
    }

    pub(crate) fn access(&self) -> LeafAccess {
        self.access
    }

    /// Compute the complete target descriptor set before any joint
    /// admission writes. Existing claims already provide all edit capacity.
    pub(crate) fn prepare_protection(&self, target: LeafAccess) -> Result<Protection, TableError> {
        if self.phase != TranslationPhase::Active || self.protection.is_some() {
            return Err(TableError::State);
        }
        if !matches!(
            (self.access, target),
            (LeafAccess::ReadWrite, LeafAccess::ReadOnly)
                | (LeafAccess::ReadOnly, LeafAccess::ReadWrite)
        ) {
            return Err(TableError::Scope);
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
                .advance(ByteLength::new(offset as u64 * PAGE))
                .ok_or(TableError::Layout)?;
            descriptors[offset] = leaf
                .position
                .store
                .format
                .leaf(physical, 0, target, Memory::Normal)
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
    pub(crate) fn begin_protection(&mut self, protection: Protection) {
        assert_eq!(self.phase, TranslationPhase::Active);
        assert!(self.protection.is_none());
        self.protection = Some(protection);
        self.phase = TranslationPhase::Protecting;
    }

    fn address(&self, index: usize) -> InternalAddress {
        self.range
            .start()
            .advance(ByteLength::new(index as u64 * PAGE))
            .expect("original checked translation range")
    }
}

pub(super) fn claim(page: &TablePage, index: usize) -> bool {
    page.claims[index / 64] & (1 << (index % 64)) != 0
}

fn set_claim(page: &mut TablePage, index: usize, value: bool) {
    let bit = 1 << (index % 64);
    if value {
        page.claims[index / 64] |= bit;
    } else {
        page.claims[index / 64] &= !bit;
    }
}

fn matches_leaf(format: TableFormat, expected: u64, observed: u64) -> bool {
    match format {
        // Only native Accessed/Dirty changes are allowed in this IA-32e
        // profile. RISC-V sets A/D eagerly; Arm excludes hardware updates.
        TableFormat::X86_64(format) => format.matches_leaf(expected, observed),
        _ => observed == expected,
    }
}

impl LocalRoot<'_, '_> {
    /// Prepare the complete contiguous base-page range. The original
    /// caller supplies all actual intermediate table paths before this
    /// operation. No descriptor or claim is changed if any check fails.
    pub fn prepare_translation(
        &mut self,
        address: InternalAddress,
        physical: PhysicalAddress,
        length: ByteLength,
        access: LeafAccess,
        mode: TurnMode,
    ) -> Result<LocalTranslation, TableError> {
        if !address.get().is_multiple_of(PAGE)
            || !physical.get().is_multiple_of(PAGE)
            || length.get() == 0
            || !length.get().is_multiple_of(PAGE)
            || access == LeafAccess::ReadExecute
        {
            return Err(TableError::Layout);
        }
        let pages = length.get() / PAGE;
        if pages > LEAVES as u64 {
            return Err(TableError::Exhausted);
        }
        let range = address.range(length).ok_or(TableError::Layout)?;
        let physical = physical.range(length).ok_or(TableError::Layout)?;
        let count = self
            .translations
            .checked_add(1)
            .ok_or(TableError::Exhausted)?;
        let mut leaves = [const { None }; LEAVES];
        for (offset, target) in leaves.iter_mut().take(pages as usize).enumerate() {
            let offset = ByteLength::new(offset as u64 * PAGE);
            let address = range.start().advance(offset).expect("checked range");
            let physical = physical
                .start()
                .advance(offset)
                .expect("checked physical range");
            let Path::Leaf(position) = self.path(address, mode)? else {
                return Err(TableError::Scope);
            };
            let index = coordinate(position.store.format, address, 0).ok_or(TableError::Layout)?;
            assert!(index < ENTRIES);
            let descriptor = position
                .store
                .format
                .leaf(physical, 0, access, Memory::Normal)
                .ok_or(TableError::Layout)?;
            *target = Some(Leaf {
                position,
                slot: position.store.cell_slot(position.id)?,
                index,
                descriptor,
                phase: TranslationPhase::Prepared,
            });
        }

        let mut workspace = TurnWorkspace::<4>::new();
        let mut plan = workspace.plan();
        for leaf in leaves.iter().flatten() {
            plan.insert(&leaf.position.store.state)
                .expect("at most two original leaf tables");
            leaf.slot.plan(&mut plan);
        }
        plan.acquire(mode, |held| {
            // Recheck every actual claim under the same complete protection.
            for leaf in leaves.iter().flatten() {
                let position = leaf.position;
                let (state, mut cell) = leaf.slot.together(held, &position.store.state);
                position.store.check(state, position.id)?;
                let page = position.page(&mut state.node)?;
                let word = page
                    .cell
                    .retained_word(&mut cell, &page.access, leaf.index)?;
                if claim(page, leaf.index) || unsafe { word.as_ptr().read_volatile() } != 0 {
                    return Err(TableError::Occupied);
                }
            }
            // All checks have succeeded. No fallible claim or table allocation
            // follows. The same original protection covers the entire range.
            for leaf in leaves.iter().flatten() {
                let position = leaf.position;
                let (state, _) = leaf.slot.together(held, &position.store.state);
                let page = position.page(&mut state.node).expect("preflighted table");
                set_claim(page, leaf.index, true);
            }
            Ok::<(), TableError>(())
        })??;
        self.translations = count;
        Ok(LocalTranslation {
            root: self.id,
            range,
            physical,
            access,
            leaves,
            phase: TranslationPhase::Prepared,
            protection: None,
        })
    }

    fn check_translation(&self, translation: &LocalTranslation) -> Result<(), TableError> {
        if self.has_pending_edit() {
            return Err(TableError::State);
        }
        if translation.root != self.id || self.installed().is_none() {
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
    pub unsafe fn install_translation(
        &mut self,
        translation: &mut LocalTranslation,
        mode: TurnMode,
    ) -> Result<(), TableError> {
        self.check_translation(translation)?;
        match translation.phase {
            TranslationPhase::Prepared | TranslationPhase::Installing => {}
            TranslationPhase::Active => return Ok(()),
            _ => return Err(TableError::State),
        }
        translation.phase = TranslationPhase::Installing;
        if unsafe { self.install_step(translation, mode) }? {
            translation.phase = TranslationPhase::Active;
        }
        Ok(())
    }

    unsafe fn install_step(
        &mut self,
        translation: &mut LocalTranslation,
        mode: TurnMode,
    ) -> Result<bool, TableError> {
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
                    let word = page.cell.retained_word(held, &page.access, leaf.index)?;
                    if !claim(page, leaf.index) || unsafe { word.as_ptr().read_volatile() } != 0 {
                        return Err(TableError::State);
                    }
                    leaf.phase = TranslationPhase::Installing;
                    unsafe { word.as_ptr().write_volatile(leaf.descriptor.to_le()) };
                    Ok(())
                })?;
            }
            TranslationPhase::Installing => {}
            _ => return Err(TableError::State),
        }
        unsafe { self.control.synchronize_leaf(self.next, address) }.map_err(TableError::Switch)?;
        let position = leaf.position;
        position.store.with_node(position.id, mode, |node, held| {
            let page = position.page(node)?;
            let word = page.cell.retained_word(held, &page.access, leaf.index)?;
            let observed = u64::from_le(unsafe { word.as_ptr().read_volatile() });
            if !claim(page, leaf.index)
                || !matches_leaf(position.store.format, leaf.descriptor, observed)
            {
                return Err(TableError::State);
            }
            Ok(())
        })?;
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
        translation: &mut LocalTranslation,
        mode: TurnMode,
    ) -> Result<(), TableError> {
        self.check_translation(translation)?;
        if translation.phase == TranslationPhase::Active && translation.protection.is_none() {
            return Ok(());
        }
        if translation.phase != TranslationPhase::Protecting {
            return Err(TableError::State);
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
            unsafe { self.break_leaf(leaf, address, mode) }?;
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
        leaf: &mut Leaf,
        address: InternalAddress,
        mode: TurnMode,
    ) -> Result<(), TableError> {
        let position = leaf.position;
        if matches!(
            leaf.phase,
            TranslationPhase::Installing | TranslationPhase::Active
        ) {
            position.store.with_node(position.id, mode, |node, held| {
                let page = position.page(node)?;
                let word = page.cell.retained_word(held, &page.access, leaf.index)?;
                let observed = u64::from_le(unsafe { word.as_ptr().read_volatile() });
                if !claim(page, leaf.index)
                    || !matches_leaf(position.store.format, leaf.descriptor, observed)
                {
                    return Err(TableError::State);
                }
                leaf.phase = TranslationPhase::Removing;
                unsafe { word.as_ptr().write_volatile(0) };
                Ok(())
            })?;
        }
        if leaf.phase == TranslationPhase::Removing {
            unsafe { self.control.synchronize_leaf(self.next, address) }
                .map_err(TableError::Switch)?;
        } else if leaf.phase != TranslationPhase::Prepared {
            return Err(TableError::State);
        }
        position.store.with_node(position.id, mode, |node, held| {
            let page = position.page(node)?;
            let word = page.cell.retained_word(held, &page.access, leaf.index)?;
            if !claim(page, leaf.index) || unsafe { word.as_ptr().read_volatile() } != 0 {
                return Err(TableError::State);
            }
            Ok(())
        })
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
        translation: &mut LocalTranslation,
        mode: TurnMode,
    ) -> Result<(), TableError> {
        if translation.root != self.id {
            return Err(TableError::Scope);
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
        unsafe { self.break_leaf(leaf, address, mode) }?;
        position.store.with_node(position.id, mode, |node, held| {
            let page = position.page(node)?;
            let word = page.cell.retained_word(held, &page.access, leaf.index)?;
            if !claim(page, leaf.index) || unsafe { word.as_ptr().read_volatile() } != 0 {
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
