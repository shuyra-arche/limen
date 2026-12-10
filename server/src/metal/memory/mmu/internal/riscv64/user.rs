//! Explicit User leaves for a privately prepared Sv39 root.

use super::super::{InternalFormat, OwnedTable, descriptor::PAGE_BYTES, table::install_private};
use crate::metal::{
    memory::mmu::{
        table::{TableError, TableId},
        treaty::{LeafAccess, TableMaterial},
    },
    sync::treaty::TurnMode,
};
use limen_treaty::model::{ByteLength, PhysicalAddress, PhysicalRange};

/// Construct a User leaf in the original private level-zero page table.
///
/// # Safety
/// The trusted root owner holds a Normal RAM page and its exact permission,
/// links the table only at its authorized User address, and keeps the page
/// and original mapping obligation through native retirement. Neither the
/// encoded PTE nor a physical range supplies that authority by itself.
pub unsafe fn map_user_page<M: TableMaterial>(
    table: &OwnedTable<M>,
    id: TableId,
    index: usize,
    owned: PhysicalRange,
    physical: PhysicalAddress,
    access: LeafAccess,
    mode: TurnMode,
) -> Result<(), TableError<M::Error>> {
    let InternalFormat::Riscv64(format) = table.format else {
        return Err(TableError::Layout);
    };
    let page = physical
        .range(ByteLength::new(PAGE_BYTES))
        .ok_or(TableError::Layout)?;
    if table.level != 0 || !owned.covers(page) {
        return Err(TableError::Layout);
    }
    let leaf = format
        .user_page(physical, access)
        .ok_or(TableError::Layout)?;
    install_private(table, id, index, leaf, mode)
}

#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal::memory::mmu::internal) mod words {
    use super::{PAGE_BYTES, PhysicalAddress, PhysicalRange, TableError};
    use crate::metal::{
        memory::mmu::{
            internal::{
                Usage,
                riscv64::{context::Context, format::Format},
            },
            sv::{ACCESSED, DIRTY, PageNumber, READ, USER, WRITE},
            treaty::TableMaterial,
        },
        processor::{executor::riscv64::entry, treaty},
        sync::treaty::TurnMode,
    };
    use core::{arch::asm, mem::size_of};
    use limen_treaty::model::{ByteLength, InternalAddress};

    const SUM: usize = 1 << 18;
    const VALID: u64 = 1;
    const PPN: u64 = PageNumber::MASK << 10;
    const MAX_WORDS: usize = 5;

    impl<M: TableMaterial> Usage<'_, '_, M> {
        /// Read bounded ordinary User data from one exact retained Sv39 leaf.
        ///
        /// # Safety
        /// The original root owner retains the supplied ordinary, side-effect
        /// free RAM page and its access for this whole native operation.
        /// Keep the exact local installation and ordinary masked supervisor
        /// profile; no outside native authority may edit the owned tree or
        /// withdraw the RAM, and no outer Turn/Protection can be held.
        /// This is not a general faulting User copy.
        pub unsafe fn read_user_words<const N: usize>(
            &mut self,
            address: InternalAddress,
            owned: PhysicalRange,
            mode: TurnMode,
        ) -> Result<[u64; N], TableError<M::Error>> {
            let address = self.user_words::<N>(address, owned, false, false, mode)?;
            Ok(unsafe { load_words(address) })
        }

        /// Write bounded ordinary User data to one exact retained Sv39 leaf.
        ///
        /// # Safety
        /// The original root owner retains the actual writable RAM page and
        /// exclusive access against concurrent writes and Rust references.
        /// The same installation and native profile conditions as
        /// [Self::read_user_words] apply.
        pub unsafe fn write_user_words<const N: usize>(
            &mut self,
            address: InternalAddress,
            owned: PhysicalRange,
            words: [u64; N],
            mode: TurnMode,
        ) -> Result<(), TableError<M::Error>> {
            let address = self.user_words::<N>(address, owned, true, false, mode)?;
            unsafe { store_words(address, words) };
            Ok(())
        }

        pub(in crate::metal::memory::mmu::internal) fn user_words<const N: usize>(
            &self,
            address: InternalAddress,
            owned: PhysicalRange,
            write: bool,
            initial: bool,
            mode: TurnMode,
        ) -> Result<usize, TableError<M::Error>> {
            let start = address.get();
            if N == 0 || N > MAX_WORDS || start == 0 || !start.is_multiple_of(8) {
                return Err(TableError::Layout);
            }
            let tail = (N * size_of::<u64>() - 1) as u64;
            if start >= 1 << 38 || start % PAGE_BYTES + tail >= PAGE_BYTES {
                return Err(TableError::Scope);
            }
            if !treaty::can_switch() {
                return Err(TableError::State);
            }
            let (_, native) = self.installed().ok_or(TableError::State)?;
            if Context::current().and_then(Context::mode) != Some(Format::Sv39) {
                return Err(TableError::Scope);
            }
            let value = self.read_base_leaf(address, initial, mode)?;
            let required = VALID | READ | USER | ACCESSED | if write { WRITE | DIRTY } else { 0 };
            // Limit to the base, non-executable, normal-memory User profile.
            // SUM is not proof of U; it also permits supervisor-only pages.
            let permitted = PPN | VALID | READ | WRITE | USER | ACCESSED | DIRTY;
            if value & required != required || value & !permitted != 0 {
                return Err(TableError::Scope);
            }
            let physical = PhysicalAddress::new(((value & PPN) >> 10) * PAGE_BYTES);
            let page = physical
                .range(ByteLength::new(PAGE_BYTES))
                .ok_or(TableError::Scope)?;
            if !owned.covers(page) {
                return Err(TableError::Scope);
            }
            if !copy_profile() || !native.is_current() {
                return Err(TableError::State);
            }
            usize::try_from(start).map_err(|_| TableError::Layout)
        }
    }
    /// Copy one word from a qualified, retained User View.
    ///
    /// # Safety
    /// The caller jointly holds the exact active view of this installed
    /// context, continuous ordinary-data access and its backing. The native
    /// mapping cannot change until the copy completes.
    pub(crate) unsafe fn copy_view_word(
        context: crate::metal::memory::mmu::treaty::Context,
        address: u64,
        write: Option<u64>,
    ) -> Option<u64> {
        let status = entry::status();
        if !status.masked()
            || status.bits() & SUM != 0
            || !context.is_current()
            || !crate::metal::memory::mmu::internal::user_buffer_word(address)
        {
            return None;
        }
        let address = address as usize;
        match write {
            Some(word) => {
                unsafe { store_words(address, [word]) };
                Some(word)
            }
            None => Some(unsafe { load_words::<1>(address) }[0]),
        }
    }

    pub(in crate::metal::memory::mmu::internal) fn copy_profile() -> bool {
        let status = entry::status();
        status.masked() && status.bits() & SUM == 0 && treaty::can_switch()
    }

    /// The installed leaf has been qualified, and the caller retains its
    /// normal RAM backing until these native accesses finish.
    pub(in crate::metal::memory::mmu::internal) unsafe fn load_words<const N: usize>(
        address: usize,
    ) -> [u64; N] {
        let mut words = [0; N];
        for (index, word) in words.iter_mut().enumerate() {
            let value: u64;
            // No lock or callback in the SUM window. A/NX/U and the
            // actual retained RAM backing were checked before accessing it.
            unsafe {
                asm!(
                    "csrs sstatus, {sum}",
                    "ld {value}, 0({address})",
                    "csrc sstatus, {sum}",
                    sum = in(reg) SUM,
                    address = in(reg) address + index * size_of::<u64>(),
                    value = out(reg) value,
                    options(nostack),
                );
            }
            *word = u64::from_le(value);
        }
        words
    }

    /// Same proof as load_words, and the retained leaf must be writable.
    pub(in crate::metal::memory::mmu::internal) unsafe fn store_words<const N: usize>(
        address: usize,
        words: [u64; N],
    ) {
        for (index, word) in words.into_iter().enumerate() {
            unsafe {
                asm!(
                    "csrs sstatus, {sum}",
                    "sd {value}, 0({address})",
                    "csrc sstatus, {sum}",
                    sum = in(reg) SUM,
                    address = in(reg) address + index * size_of::<u64>(),
                    value = in(reg) word.to_le(),
                    options(nostack),
                );
            }
        }
    }
}
