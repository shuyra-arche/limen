//! Bounded Sv39 address handoff for a trusted RV64 major image.
use core::ops::Range;
use metal::memory::mmu::{
    internal::riscv64::{context::Context, format::Format},
    riscv64::SupervisorOperations,
};
use metal::model::{ByteLength, PhysicalAddress, PhysicalRange};
use metal::{memory::mmu::riscv64::BootHandoff, processor::execution::riscv64::SIE};

// The handoff and live root must use the same image-selected transport.
unsafe extern "Rust" {
    safe static LIMEN_RISCV_TRANSLATION: SupervisorOperations;
}

const PAGE: usize = 4096;
const SLOTS: usize = 512;
const SPAN: usize = PAGE * SLOTS;
// Debug images can cross the second 2 MiB boundary. Only link live prefixes.
const IMAGE_LEAVES: usize = 3;
const LOW_END: usize = 1 << 38;
pub const STABLE: usize = 0xffff_ffc0_0000_0000;
const STACK_SLOT: usize = 3;
const IMAGE_FIXED_PAGES: usize = 2;
const MAX_STACK_PAGES: usize = 16;
const DESCRIPTION_SLOT: usize = 32;
pub const DESCRIPTION: usize = STABLE + DESCRIPTION_SLOT * PAGE;
// A bounded DTB header view, not a claim that the full tree survives.
const HEADER_BYTES: usize = 40;

const VALID: u64 = 1;
const READ: u64 = 1 << 1;
const WRITE: u64 = 1 << 2;
const EXECUTE: u64 = 1 << 3;
const ACCESSED: u64 = 1 << 6;
const DIRTY: u64 = 1 << 7;

/// Physical boundaries from the trusted linker image, plus its stable entry.
/// The stable load contains one page each of code and read-only data,
/// followed by the aligned, bounded stack supplied by this image.
#[derive(Clone)]
pub struct Image {
    pub low_entry: usize,
    pub low_read_only: usize,
    pub low_writable: usize,
    pub stable_load: usize,
    pub stable_entry: usize,
    pub stable_vector: usize,
}

#[derive(Debug, Eq, PartialEq)]
pub enum Reject {
    Geometry,
    Entry,
    Overlap,
    Supply,
    Machine,
}

#[repr(C, align(4096))]
struct Table([u64; SLOTS]);

/// Supplied boot tables; they are not ordinary Nest or Allocation material.
#[repr(C, align(4096))]
pub struct Tables {
    root: Table,
    low_branch: Table,
    image_leaves: [Table; IMAGE_LEAVES],
    high_branch: Table,
    high_leaf: Table,
    ram_leaf: Table,
    description_leaf: Table,
}

impl Tables {
    /// Initialize the reserved pages in place. Returning these tables by
    /// value at runtime can exhaust the Major stack before paging is active.
    pub fn initialize(storage: &mut core::mem::MaybeUninit<Self>) -> &mut Self {
        // Tables contains only arrays of u64 entries. Zero is valid for
        // every entry and denotes an invalid Sv39 descriptor.
        unsafe {
            storage.as_mut_ptr().write_bytes(0, 1);
            storage.assume_init_mut()
        }
    }

    /// For statically allocated tables.
    pub const fn empty() -> Self {
        Self {
            root: Table([0; SLOTS]),
            low_branch: Table([0; SLOTS]),
            image_leaves: [const { Table([0; SLOTS]) }; IMAGE_LEAVES],
            high_branch: Table([0; SLOTS]),
            high_leaf: Table([0; SLOTS]),
            ram_leaf: Table([0; SLOTS]),
            description_leaf: Table([0; SLOTS]),
        }
    }
}

/// The original supplied tables must remain reserved while this root is active.
#[must_use]
pub struct Prepared<'a> {
    tables: &'a mut Tables,
    code: Range<usize>,
    stack: Range<usize>,
    stack_top: usize,
    entry: usize,
    vector: usize,
    load: usize,
    description: usize,
}

fn index(address: usize, level: usize) -> usize {
    address >> (12 + 9 * level) & (SLOTS - 1)
}

fn pte(physical: usize, flags: u64) -> u64 {
    ((physical as u64 >> 12) << 10) | flags | VALID
}

impl Image {
    fn check(&self, image: PhysicalRange, description: Range<usize>) -> Result<(), Reject> {
        let start = image.start().get() as usize;
        let end = image.end().get() as usize;
        let stack_bytes = end
            .checked_sub(
                self.stable_load
                    .checked_add(IMAGE_FIXED_PAGES * PAGE)
                    .ok_or(Reject::Geometry)?,
            )
            .ok_or(Reject::Geometry)?;
        if start == 0
            || stack_bytes == 0
            || !stack_bytes.is_multiple_of(PAGE)
            || stack_bytes / PAGE > MAX_STACK_PAGES
            || end > LOW_END
            || [
                start,
                self.low_read_only,
                self.low_writable,
                self.stable_load,
            ]
            .iter()
            .any(|address| !address.is_multiple_of(PAGE))
            || !(start < self.low_read_only
                && self.low_read_only < self.low_writable
                && self.low_writable < self.stable_load)
            || index(start, 2) != index(self.stable_load - 1, 2)
            || (self.stable_load - 1) / SPAN - start / SPAN >= IMAGE_LEAVES
        {
            return Err(Reject::Geometry);
        }
        if self.low_entry != start
            || !(STABLE..STABLE + PAGE - 4).contains(&self.stable_entry)
            || !self.stable_entry.is_multiple_of(2)
            || !(STABLE..STABLE + PAGE - 4).contains(&self.stable_vector)
            || !self.stable_vector.is_multiple_of(4)
        {
            return Err(Reject::Entry);
        }
        if description.start >= description.end {
            return Err(Reject::Geometry);
        }
        if description.start < end && start < description.end {
            return Err(Reject::Overlap);
        }
        let header_end = description
            .start
            .checked_add(HEADER_BYTES)
            .ok_or(Reject::Geometry)?;
        if description.start == 0
            || !description.start.is_multiple_of(8)
            || header_end > description.end
            || (header_end - 1) / PAGE != description.start / PAGE
            || description.end > LOW_END
        {
            return Err(Reject::Geometry);
        }
        Ok(())
    }

    /// Fill the bounded initial translation only after checking all ranges.
    ///
    /// # Safety
    /// The linker layout must describe the actual reserved image and bytes
    /// exposed through the current identity relationship. The supplied description
    /// is the original admitted, immutable DTB; its first physical page remains
    /// reserved throughout the switch. The tables have
    /// no other writer, owner or hardware user. No low-address borrow outside
    /// the retained pages is used across entry.
    pub unsafe fn prepare<'a>(
        self,
        image: PhysicalRange,
        description: Range<usize>,
        stack: Range<usize>,
        tables: &'a mut Tables,
    ) -> Result<Prepared<'a>, Reject> {
        unsafe { self.prepare_with_ram(image, description, stack, None, tables) }
    }

    /// Retain a qualified writable identity RAM window and its live DTB.
    ///
    /// Without the window, only the bounded stable DTB header is retained.
    /// The window path also preserves the original read-only identity pages
    /// so an already borrowed firmware description can outlive the switch.
    /// The table supply may lie in the writable image or wholly inside
    /// this window, where it can have a separate physical owner.
    ///
    /// # Safety
    /// The same ownership and continuity requirements as prepare apply. RAM
    /// has been independently checked and admitted for this exact major, is
    /// ordinary resident memory, and remains reserved through replacement.
    /// No other code or device may access the exclusive boot materials there.
    pub unsafe fn prepare_with_ram<'a>(
        self,
        image: PhysicalRange,
        description: Range<usize>,
        stack: Range<usize>,
        ram: Option<PhysicalRange>,
        tables: &'a mut Tables,
    ) -> Result<Prepared<'a>, Reject> {
        let base = core::ptr::from_mut(tables).addr();
        let end = base
            .checked_add(core::mem::size_of::<Tables>())
            .ok_or(Reject::Supply)?;
        self.check(image, description.clone())?;
        if stack.start < self.low_writable
            || stack.end > self.stable_load
            || stack.start >= stack.end
            || (base < stack.end && stack.start < end)
        {
            return Err(Reject::Supply);
        }
        let first_image = self.low_entry / SPAN;
        let image_windows = first_image..=(self.stable_load - 1) / SPAN;
        let ram = if let Some(window) = ram {
            let start = window.start().get() as usize;
            let end = window.end().get() as usize;
            if image.overlaps(window) || start < description.end && description.start < end {
                return Err(Reject::Overlap);
            }
            if start == 0
                || end > LOW_END
                || !start.is_multiple_of(PAGE)
                || !end.is_multiple_of(PAGE)
                || index(start, 2) != index(self.low_entry, 2)
                || start / SPAN != (end - 1) / SPAN
                || image_windows.contains(&(start / SPAN))
            {
                return Err(Reject::Geometry);
            }
            Some(start..end)
        } else {
            None
        };
        let image_supply = self.low_writable <= base && end <= self.stable_load;
        let window_supply = ram
            .as_ref()
            .is_some_and(|window| window.start <= base && end <= window.end);
        if !image_supply && !window_supply {
            return Err(Reject::Supply);
        }
        let description_pages = if let Some(window) = &ram {
            let first = description.start & !(PAGE - 1);
            let end = description
                .end
                .checked_add(PAGE - 1)
                .ok_or(Reject::Geometry)?
                & !(PAGE - 1);
            if first == 0
                || index(first, 2) != index(self.low_entry, 2)
                || first / SPAN != (end - 1) / SPAN
                || image_windows.contains(&(first / SPAN))
                || index(first, 1) == index(window.start, 1)
            {
                return Err(Reject::Geometry);
            }
            Some(first..end)
        } else {
            None
        };
        for table in [
            &mut tables.root,
            &mut tables.low_branch,
            &mut tables.high_branch,
            &mut tables.high_leaf,
            &mut tables.ram_leaf,
            &mut tables.description_leaf,
        ] {
            table.0.fill(0);
        }
        for table in &mut tables.image_leaves {
            table.0.fill(0);
        }
        let address = |table: &Table| core::ptr::from_ref(table).addr();
        tables.root.0[index(self.low_entry, 2)] = pte(address(&tables.low_branch), 0);
        tables.root.0[index(STABLE, 2)] = pte(address(&tables.high_branch), 0);
        // Every linked low-image window has its own prepaid leaf table;
        // unrelated RAM and the firmware description cannot alias these slots.
        for window in image_windows {
            tables.low_branch.0[index(window * SPAN, 1)] =
                pte(address(&tables.image_leaves[window - first_image]), 0);
        }
        tables.high_branch.0[index(STABLE, 1)] = pte(address(&tables.high_leaf), 0);
        for (range, flags) in [
            (self.low_entry..self.low_read_only, READ | EXECUTE),
            (self.low_read_only..self.low_writable, READ),
            (self.low_writable..self.stable_load, READ | WRITE | DIRTY),
        ] {
            for page in range.step_by(PAGE) {
                let leaf = &mut tables.image_leaves[page / SPAN - first_image];
                leaf.0[index(page, 0)] = pte(page, flags | ACCESSED);
            }
        }
        if let Some(window) = ram {
            tables.low_branch.0[index(window.start, 1)] = pte(address(&tables.ram_leaf), 0);
            for page in window.step_by(PAGE) {
                tables.ram_leaf.0[index(page, 0)] = pte(page, READ | WRITE | ACCESSED | DIRTY);
            }
        }
        if let Some(range) = description_pages {
            tables.low_branch.0[index(range.start, 1)] = pte(address(&tables.description_leaf), 0);
            for page in range.step_by(PAGE) {
                tables.description_leaf.0[index(page, 0)] = pte(page, READ | ACCESSED);
            }
        }
        // The stable physical pages have no low alias. The page before the
        // stable stack, page zero and all other private leaves stay absent.
        tables.high_leaf.0[0] = pte(self.stable_load, READ | EXECUTE | ACCESSED);
        tables.high_leaf.0[1] = pte(self.stable_load + PAGE, READ | ACCESSED);
        let stack_pages =
            (image.end().get() as usize - self.stable_load) / PAGE - IMAGE_FIXED_PAGES;
        for page in 0..stack_pages {
            tables.high_leaf.0[STACK_SLOT + page] = pte(
                self.stable_load + (IMAGE_FIXED_PAGES + page) * PAGE,
                READ | WRITE | ACCESSED | DIRTY,
            );
        }
        let offset = description.start % PAGE;
        tables.high_leaf.0[DESCRIPTION_SLOT] = pte(description.start - offset, READ | ACCESSED);
        Ok(Prepared {
            tables,
            code: self.low_entry..self.low_read_only,
            stack,
            stack_top: STABLE + (STACK_SLOT + stack_pages) * PAGE,
            entry: self.stable_entry,
            vector: self.stable_vector,
            load: self.stable_load,
            description: DESCRIPTION + offset,
        })
    }
}

impl Prepared<'_> {
    /// Physical geometry of the complete original table supply. Keeping
    /// these bounds does not by itself grant access or permit reuse.
    pub fn table_storage(&self) -> PhysicalRange {
        PhysicalAddress::new(core::ptr::from_ref(self.tables).addr() as u64)
            .range(ByteLength::new(core::mem::size_of::<Tables>() as u64))
            .expect("original table pages checked before preparation")
    }

    /// The exact planned context, not proof of admission or installation.
    pub fn context(&self) -> Context {
        Context::paged(Format::Sv39, self.table_storage().start())
            .expect("original table pages checked before preparation")
    }
}

impl Prepared<'static> {
    /// Enter the stable image without returning on a confirmed switch.
    ///
    /// # Safety
    /// Only the admitted major hart may call this operation. It must own
    /// stage one exclusively with no live ordinary Turn or local guard.
    /// The original terminal vector, stack and backing stay live. The
    /// stable entry receives expected SATP, high SP, high STVEC and the
    /// original stable load PA in a0..a3, the stable DTB header VA in a4,
    /// the original first DTB word in a5 and caller arguments in a6/a7.
    /// It installs SP and STVEC
    /// before ordinary calls, preserves original material and does not return.
    pub unsafe fn enter(
        self,
        expected_header: u64,
        arguments: [usize; 2],
    ) -> Result<core::convert::Infallible, Reject> {
        let operations = &LIMEN_RISCV_TRANSLATION;
        let before = unsafe { (operations.boot_controls)() };
        if before.satp != 0
            || before.status & SIE != 0
            || !self.stack.contains(&before.stack)
            || before.vector & 3 != 0
            || !self.code.contains(&before.vector)
            || !self.code.contains(&before.pc)
            || !self
                .code
                .contains(&(operations.enter as *const () as usize))
        {
            return Err(Reject::Machine);
        }
        let handoff = BootHandoff {
            satp: self.context().bits(),
            stack: self.stack_top,
            vector: self.vector,
            load: self.load,
            description: self.description,
            first_word: expected_header,
            arguments,
            entry: self.entry,
        };
        // The only return from the native handoff proves that Bare is unchanged.
        unsafe { (operations.enter)(handoff) };
        Err(Reject::Machine)
    }
}
