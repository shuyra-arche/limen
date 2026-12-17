//! Explicit User leaves for a privately prepared Sv39 root.

use super::super::{OwnedTable, descriptor::PAGE_BYTES, table::install_private};
use crate::memory::mmu::{
    table::{TableError, TableId},
    treaty::{LeafAccess, TableMaterial},
};
use crate::model::{ByteLength, PhysicalAddress, PhysicalRange};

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
    mode: M::Mode,
) -> Result<(), TableError<M::Error>> {
    if table.format.profile::<super::format::Format>().is_none() {
        return Err(TableError::Layout);
    };
    let page = physical
        .range(ByteLength::new(PAGE_BYTES))
        .ok_or(TableError::Layout)?;
    if table.level != 0 || !owned.covers(page) {
        return Err(TableError::Layout);
    }
    let leaf = table
        .format
        .normal_leaf(
            physical,
            crate::memory::mmu::treaty::Privilege::User,
            access,
        )
        .ok_or(TableError::Layout)?;
    install_private(table, id, index, leaf, mode)
}

#[cfg(target_arch = "riscv64")]
#[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
pub(in crate::memory::mmu::internal) mod words {
    use super::super::LIMEN_RISCV_TRANSLATION;
    use super::{PAGE_BYTES, PhysicalRange, TableError};
    use crate::memory::mmu::riscv64::SUM;
    use crate::model::{ByteLength, InternalAddress};
    use crate::{
        memory::mmu::{
            internal::{
                Usage,
                control::Domain,
                riscv64::{context::Context, format::Format},
                user_buffer::UserBuffer,
            },
            treaty::TableMaterial,
        },
        processor::{executor::backend::entry, treaty},
    };
    use core::mem::size_of;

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
            mode: M::Mode,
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
            mode: M::Mode,
        ) -> Result<(), TableError<M::Error>> {
            let address = self.user_words::<N>(address, owned, true, false, mode)?;
            unsafe { store_words(address, &words) };
            Ok(())
        }

        pub(in crate::memory::mmu::internal) fn user_words<const N: usize>(
            &self,
            address: InternalAddress,
            owned: PhysicalRange,
            write: bool,
            initial: bool,
            mode: M::Mode,
        ) -> Result<usize, TableError<M::Error>> {
            let start = address.get();
            if N == 0
                || N > PAGE_BYTES as usize / size_of::<u64>()
                || (N > MAX_WORDS && !initial)
                || start == 0
                || !start.is_multiple_of(8)
            {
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
            let format = self.installed_format();
            if format.profile() != Some(Format::Sv39) {
                return Err(TableError::Scope);
            }
            let physical = format.user_data(value, write).ok_or(TableError::Scope)?;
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
        context: crate::memory::mmu::treaty::Context,
        address: u64,
        write: Option<u64>,
    ) -> Option<u64> {
        let status = entry::status();
        if !status.masked()
            || status.bits() & SUM != 0
            || !context.is_current()
            || !crate::memory::mmu::internal::user_buffer_word(address)
        {
            return None;
        }
        let address = address as usize;
        match write {
            Some(word) => {
                unsafe { store_words(address, &[word]) };
                Some(word)
            }
            None => Some(unsafe { load_words::<1>(address) }[0]),
        }
    }

    pub(in crate::memory::mmu::internal) fn copy_profile() -> bool {
        let status = entry::status();
        status.masked() && status.bits() & SUM == 0 && treaty::can_switch()
    }

    /// The installed leaf has been qualified, and the caller retains its
    /// normal RAM backing until these native accesses finish.
    pub(in crate::memory::mmu::internal) unsafe fn load_words<const N: usize>(
        address: usize,
    ) -> [u64; N] {
        let mut words = [0; N];
        unsafe { load_slice(address, &mut words) };
        words
    }

    /// Same proof as load_words for the entire supplied slice.
    unsafe fn load_slice(address: usize, words: &mut [u64]) {
        let read_word = LIMEN_RISCV_TRANSLATION.read_user_word;
        for (index, word) in words.iter_mut().enumerate() {
            let value = unsafe { read_word(address + index * size_of::<u64>()) };
            *word = u64::from_le(value);
        }
    }

    /// Same proof as load_words, and the retained leaf must be writable.
    pub(in crate::memory::mmu::internal) unsafe fn store_words(address: usize, words: &[u64]) {
        let write_word = LIMEN_RISCV_TRANSLATION.write_user_word;
        for (index, word) in words.iter().enumerate() {
            unsafe { write_word(address + index * size_of::<u64>(), word.to_le()) };
        }
    }

    impl UserBuffer for Domain {
        const SUPPORTED: bool = true;

        fn appoint<const N: usize, M: TableMaterial>(
            usage: &Usage<'_, '_, M>,
            (address, owned): (InternalAddress, PhysicalRange),
            write: bool,
            mode: M::Mode,
        ) -> Result<usize, TableError<M::Error>> {
            usage.user_words::<N>(address, owned, write, true, mode)
        }

        unsafe fn read_initial(address: usize, words: &mut [u64]) -> bool {
            if !copy_profile() {
                return false;
            }
            unsafe { load_slice(address, words) };
            true
        }

        unsafe fn write_initial(address: usize, words: &[u64]) -> bool {
            if !copy_profile() {
                return false;
            }
            unsafe { store_words(address, words) };
            true
        }

        fn accepts_word(address: u64) -> bool {
            address != 0 && address < 1 << 38 && address.is_multiple_of(8)
        }

        unsafe fn copy_word(
            context: crate::memory::mmu::treaty::Context,
            address: u64,
            write: Option<u64>,
        ) -> Option<u64> {
            unsafe { copy_view_word(context, address, write) }
        }
    }
}
