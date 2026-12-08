//! Bounded Sv39 address handoff for a trusted RV64 major image.
use core::{arch::asm, ops::Range};
use limen_treaty::model::PhysicalRange;

const PAGE: usize = 4096;
const SLOTS: usize = 512;
const SPAN: usize = PAGE * SLOTS;
const LOW_END: usize = 1 << 38;
pub const STABLE: usize = 0xffff_ffc0_0000_0000;
const STACK_TOP: usize = STABLE + 4 * PAGE;
const DESCRIPTION_SLOT: usize = 8;
const DESCRIPTION_VA: usize = STABLE + DESCRIPTION_SLOT * PAGE;
// A bounded DTB header view, not a claim that the full tree survives.
const HEADER_BYTES: usize = 40;

const VALID: u64 = 1;
const READ: u64 = 1 << 1;
const WRITE: u64 = 1 << 2;
const EXECUTE: u64 = 1 << 3;
const ACCESSED: u64 = 1 << 6;
const DIRTY: u64 = 1 << 7;
const SV39: usize = 8 << 60;

/// Physical boundaries from the trusted linker image, plus its stable entry.
/// The stable load is three pages: code, read-only data and stack.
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
    low_leaf: Table,
    high_branch: Table,
    high_leaf: Table,
}

impl Tables {
    pub const fn empty() -> Self {
        Self {
            root: Table([0; SLOTS]),
            low_branch: Table([0; SLOTS]),
            low_leaf: Table([0; SLOTS]),
            high_branch: Table([0; SLOTS]),
            high_leaf: Table([0; SLOTS]),
        }
    }
}

/// The original supplied tables must remain reserved while this root is active.
#[must_use]
pub struct Prepared<'a> {
    tables: &'a mut Tables,
    code: Range<usize>,
    stack: Range<usize>,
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
    fn check(
        &self,
        image: PhysicalRange,
        description: Range<usize>,
        supply: Range<usize>,
    ) -> Result<(), Reject> {
        let start = image.start().get() as usize;
        let end = image.end().get() as usize;
        let stable_end = self
            .stable_load
            .checked_add(3 * PAGE)
            .ok_or(Reject::Geometry)?;
        if start == 0
            || stable_end != end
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
            || start / SPAN != (self.stable_load - 1) / SPAN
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
        if !(self.low_writable <= supply.start && supply.end <= self.stable_load) {
            return Err(Reject::Supply);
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
        let base = core::ptr::from_mut(tables).addr();
        let end = base
            .checked_add(core::mem::size_of::<Tables>())
            .ok_or(Reject::Supply)?;
        self.check(image, description.clone(), base..end)?;
        if stack.start < self.low_writable
            || stack.end > self.stable_load
            || stack.start >= stack.end
            || (base < stack.end && stack.start < end)
        {
            return Err(Reject::Supply);
        }
        for table in [
            &mut tables.root,
            &mut tables.low_branch,
            &mut tables.low_leaf,
            &mut tables.high_branch,
            &mut tables.high_leaf,
        ] {
            table.0.fill(0);
        }
        let address = |table: &Table| core::ptr::from_ref(table).addr();
        tables.root.0[index(self.low_entry, 2)] = pte(address(&tables.low_branch), 0);
        tables.root.0[index(STABLE, 2)] = pte(address(&tables.high_branch), 0);
        tables.low_branch.0[index(self.low_entry, 1)] = pte(address(&tables.low_leaf), 0);
        tables.high_branch.0[index(STABLE, 1)] = pte(address(&tables.high_leaf), 0);
        for (range, flags) in [
            (self.low_entry..self.low_read_only, READ | EXECUTE),
            (self.low_read_only..self.low_writable, READ),
            (self.low_writable..self.stable_load, READ | WRITE | DIRTY),
        ] {
            for page in range.step_by(PAGE) {
                tables.low_leaf.0[index(page, 0)] = pte(page, flags | ACCESSED);
            }
        }
        // The stable physical pages have no low alias. The page before the
        // stable stack, page zero and all other private leaves stay absent.
        tables.high_leaf.0[0] = pte(self.stable_load, READ | EXECUTE | ACCESSED);
        tables.high_leaf.0[1] = pte(self.stable_load + PAGE, READ | ACCESSED);
        tables.high_leaf.0[3] = pte(self.stable_load + 2 * PAGE, READ | WRITE | ACCESSED | DIRTY);
        let offset = description.start % PAGE;
        tables.high_leaf.0[DESCRIPTION_SLOT] = pte(description.start - offset, READ | ACCESSED);
        Ok(Prepared {
            tables,
            code: self.low_entry..self.low_read_only,
            stack,
            entry: self.stable_entry,
            vector: self.stable_vector,
            load: self.stable_load,
            description: DESCRIPTION_VA + offset,
        })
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
    /// and the original first DTB word in a5. It installs SP and STVEC
    /// before ordinary calls, preserves original material and does not return.
    pub unsafe fn enter(self, expected_header: u64) -> Result<core::convert::Infallible, Reject> {
        let (satp, sstatus, sp, stvec, pc): (usize, usize, usize, usize, usize);
        unsafe {
            asm!(
                "csrr {satp}, satp", "csrr {sstatus}, sstatus", "mv {sp}, sp",
                "csrr {stvec}, stvec", "auipc {pc}, 0",
                satp = out(reg) satp, sstatus = out(reg) sstatus, sp = out(reg) sp,
                stvec = out(reg) stvec, pc = out(reg) pc, options(nostack),
            );
        }
        if satp != 0
            || sstatus & 2 != 0
            || !self.stack.contains(&sp)
            || stvec & 3 != 0
            || !self.code.contains(&stvec)
            || !self.code.contains(&pc)
        {
            return Err(Reject::Machine);
        }
        let root = core::ptr::from_mut(self.tables).addr();
        unsafe {
            asm!(
                "fence rw, rw",
                "fence.i", "sfence.vma zero, zero", "csrw satp, a0",
                "sfence.vma zero, zero", "csrr t0, satp",
                "beq t0, a0, 2f", "beqz t0, 4f",
                // Unexpected non-Bare control never returns ownership.
                "3: wfi", "j 3b",
                "2: jr {entry}", "4:",
                in("a0") SV39 | (root >> 12), in("a1") STACK_TOP,
                in("a2") self.vector, in("a3") self.load,
                in("a4") self.description, in("a5") expected_header,
                entry = in(reg) self.entry, out("t0") _, options(nostack),
            );
        }
        Err(Reject::Machine)
    }
}
