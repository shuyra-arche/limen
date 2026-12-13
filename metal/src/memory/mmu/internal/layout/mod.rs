//! Checked, allocation-free construction of an immutable supervisor layout.
//! The image owns all memory and controls. This module neither grants access
//! nor allocates pages for empty reservations.
mod budget;
mod link;
pub use budget::{Budget, Path};
pub use link::link;
mod slot;
use super::{InternalFormat, PAGE_BYTES};
use crate::{
    memory::mmu::{LeafAccess, Memory},
    model::{InternalAddress, InternalRange, PhysicalAddress},
    processor::ProcessorId,
};
pub use slot::{Material, Position, Processor, Stack, WIDTH};

const Q: u128 = PAGE_BYTES as u128;
const TOP: u128 = 1 << 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Alignment,
    Capacity,
    Address,
    Overlap,
    Identity,
    Descriptor,
    Continuity,
}

/// A nonempty interval of complete pages. The exclusive end may be 2^64.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pages {
    start: u64,
    end: u128,
}

impl Pages {
    pub fn new(start: u64, end: u128) -> Result<Self, Error> {
        if end <= u128::from(start) || end > TOP {
            return Err(Error::Address);
        }
        if !start.is_multiple_of(PAGE_BYTES) || !end.is_multiple_of(Q) {
            return Err(Error::Alignment);
        }
        Ok(Self { start, end })
    }
    pub fn start(self) -> u64 {
        self.start
    }
    pub fn end(self) -> u128 {
        self.end
    }
    pub fn bytes(self) -> u128 {
        self.end - u128::from(self.start)
    }
    pub fn intersects(self, other: Self) -> bool {
        u128::from(self.start) < other.end && u128::from(other.start) < self.end
    }
    pub fn contains(self, other: Self) -> bool {
        self.start <= other.start && self.end >= other.end
    }
    fn canonical(self, format: InternalFormat) -> bool {
        // Test first and last occupied bytes, without narrowing TOP.
        let last = (self.end - 1) as u64;
        format.index(InternalAddress::new(self.start), 0).is_some()
            && format.index(InternalAddress::new(last), 0).is_some()
            && self.start >> 63 == last >> 63
    }
}

fn align(value: u128, a: u64) -> Result<u128, Error> {
    if !a.is_power_of_two() {
        return Err(Error::Alignment);
    }
    value
        .checked_next_multiple_of(u128::from(a))
        .filter(|v| *v <= TOP)
        .ok_or(Error::Capacity)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Mapping {
    pub virtual_pages: Pages,
    pub physical: u64,
    pub access: LeafAccess,
    pub memory: Memory,
}

impl Mapping {
    /// Check every supervisor descriptor and both endpoints, including
    /// supplemental machine mappings outside the frozen Shared window.
    pub fn validate(self, format: InternalFormat) -> Result<(), Error> {
        self.backing()?;
        if !self.virtual_pages.canonical(format) {
            return Err(Error::Address);
        }
        for offset in (0..self.virtual_pages.bytes()).step_by(PAGE_BYTES as usize) {
            format
                .leaf(
                    PhysicalAddress::new(self.physical + offset as u64),
                    0,
                    self.access,
                    self.memory,
                )
                .ok_or(Error::Descriptor)?;
        }
        Ok(())
    }

    pub fn incompatible_alias(self, other: Self) -> Result<bool, Error> {
        Ok((self.access != other.access || self.memory != other.memory)
            && self.backing()?.intersects(other.backing()?))
    }
    fn backing(self) -> Result<Pages, Error> {
        Pages::new(
            self.physical,
            u128::from(self.physical) + self.virtual_pages.bytes(),
        )
    }
    fn writable(virtual_pages: Pages, physical: u64, memory: Memory) -> Self {
        Self {
            virtual_pages,
            physical,
            access: LeafAccess::ReadWrite,
            memory,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Device {
    pub physical: Pages,
    pub alignment: u64,
}

/// The image supplies normalized, disjoint fixed segments. Include full
/// inherited non-leaf coverage (even vacant entries) in reserved.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a> {
    pub private: Pages,
    pub shared: Pages,
    pub reserved: &'a [Pages],
    pub fixed: &'a [Mapping],
    pub ram: &'a [Pages],
    pub devices: &'a [Device],
    pub dynamic: u64,
    pub boundary: u64,
    pub major: ProcessorId,
    pub processors: &'a [Processor<'a>],
}

#[derive(Debug)]
pub struct Plan<'a> {
    input: Input<'a>,
    direct: Option<Pages>,
    device: Option<Pages>,
    dynamic: Option<Pages>,
    slots: Pages,
    origin: u64,
}

impl Input<'_> {
    fn blocked(&self) -> impl Iterator<Item = Pages> + '_ {
        self.reserved
            .iter()
            .copied()
            .chain(self.fixed.iter().map(|m| m.virtual_pages))
    }
    fn place(
        &self,
        cursor: &mut u128,
        length: u128,
        alignment: u64,
    ) -> Result<Option<Pages>, Error> {
        if length == 0 {
            return Ok(None);
        }
        loop {
            let base = align(*cursor, alignment.max(self.boundary))?;
            let end = align(base + length, self.boundary)?;
            if end > self.shared.end || base >= TOP {
                return Err(Error::Capacity);
            }
            let span = Pages::new(base as u64, end)?;
            if let Some(block) = self.blocked().find(|r| r.intersects(span)) {
                *cursor = block.end;
                continue;
            }
            *cursor = end;
            return Ok(Some(Pages::new(base as u64, base + length)?));
        }
    }
}

impl<'a> Plan<'a> {
    pub fn new(input: Input<'a>) -> Result<Self, Error> {
        if input.boundary < PAGE_BYTES
            || !input.boundary.is_power_of_two()
            || !input.dynamic.is_multiple_of(PAGE_BYTES)
        {
            return Err(Error::Alignment);
        }
        if input.private.intersects(input.shared) {
            return Err(Error::Overlap);
        }
        if input.processors.first().map(|p| p.id) != Some(input.major) {
            return Err(Error::Identity);
        }
        for (i, p) in input.processors.iter().enumerate() {
            if input.processors[..i].iter().any(|prior| prior.id == p.id) {
                return Err(Error::Identity);
            }
        }
        let origin = input.ram.iter().map(|p| p.start).min().unwrap_or(0);
        let top = input.ram.iter().map(|p| p.end).max().unwrap_or(0);
        let mut cursor = u128::from(input.shared.start);
        let direct = input.place(&mut cursor, top - u128::from(origin), PAGE_BYTES)?;
        let mut bytes = 0;
        let mut alignment = PAGE_BYTES;
        for device in input.devices {
            bytes = align(bytes, device.alignment)? + device.physical.bytes();
            alignment = alignment.max(device.alignment);
        }
        let device = input.place(&mut cursor, bytes, alignment)?;
        let dynamic = input.place(&mut cursor, input.dynamic.into(), PAGE_BYTES)?;
        let slots = input
            .place(
                &mut cursor,
                input.processors.len() as u128 * u128::from(WIDTH),
                WIDTH,
            )?
            .ok_or(Error::Capacity)?;
        let plan = Self {
            input,
            direct,
            device,
            dynamic,
            slots,
            origin,
        };
        plan.check_sources()?;
        Ok(plan)
    }

    /// A native bridge may occupy a reserved inherited prefix. It cannot
    /// replace Fixed or Shared pages, bypass independent write protection
    /// or give an existing physical page different rights or attributes.
    pub fn check_bridge(&self, mapping: Mapping, protected: Pages) -> Result<(), Error> {
        let backing = mapping.backing()?;
        if mapping.virtual_pages.intersects(self.input.shared) || backing.intersects(protected) {
            return Err(Error::Overlap);
        }
        self.walk(|other| {
            if mapping.virtual_pages.intersects(other.virtual_pages)
                || mapping.incompatible_alias(other)?
            {
                return Err(Error::Overlap);
            }
            Ok(())
        })
    }
    pub fn direct(&self) -> Option<Pages> {
        self.direct
    }
    pub fn devices(&self) -> Option<Pages> {
        self.device
    }
    pub fn dynamic(&self) -> Option<Pages> {
        self.dynamic
    }
    pub fn slots(&self) -> Pages {
        self.slots
    }
    pub fn slot(&self, id: ProcessorId) -> Option<u64> {
        let i = self.input.processors.iter().position(|p| p.id == id)?;
        self.slots.start.checked_add((i as u64).checked_mul(WIDTH)?)
    }
    pub fn positions(&self, id: ProcessorId, mut visit: impl FnMut(Position)) -> Result<(), Error> {
        let p = self
            .input
            .processors
            .iter()
            .find(|p| p.id == id)
            .ok_or(Error::Identity)?;
        p.pack(self.slot(id).ok_or(Error::Identity)?, |part| {
            visit(part);
            Ok(())
        })
    }

    /// Translate an entire physical extent. A hole between valid endpoints
    /// must never become a usable metadata mapping.
    pub fn direct_range(&self, physical: crate::model::PhysicalRange) -> Option<u64> {
        let start = physical.start().get();
        let end = u128::from(physical.end().get());
        let mut cursor = u128::from(start);
        while cursor < end {
            let next = self
                .input
                .ram
                .iter()
                .find(|pages| u128::from(pages.start) <= cursor && cursor < pages.end)?;
            cursor = next.end;
        }
        self.direct_address(start)
    }

    pub fn direct_address(&self, physical: u64) -> Option<u64> {
        self.input
            .ram
            .iter()
            .any(|r| r.start <= physical && u128::from(physical) < r.end)
            .then(|| self.direct.unwrap().start + (physical - self.origin))
    }

    fn walk(&self, mut visit: impl FnMut(Mapping) -> Result<(), Error>) -> Result<(), Error> {
        for &m in self.input.fixed {
            visit(m)?;
        }
        for &r in self.input.ram {
            let start = self.direct_address(r.start).ok_or(Error::Address)?;
            visit(Mapping::writable(
                Pages::new(start, u128::from(start) + r.bytes())?,
                r.start,
                Memory::Normal,
            ))?;
        }
        if let Some(window) = self.device {
            let mut cursor = window.start.into();
            for d in self.input.devices {
                let start = align(cursor, d.alignment)?;
                cursor = start + d.physical.bytes();
                visit(Mapping::writable(
                    Pages::new(start as u64, cursor)?,
                    d.physical.start,
                    Memory::Device,
                ))?;
            }
        }
        for (i, p) in self.input.processors.iter().enumerate() {
            p.pack(self.slots.start + (i as u64) * WIDTH, |part| {
                visit(Mapping::writable(
                    part.mapped,
                    part.physical,
                    Memory::Normal,
                ))
            })?;
        }
        Ok(())
    }

    fn check_sources(&self) -> Result<(), Error> {
        // A finite boot-only sweep. No secondary directory or heap is needed.
        let mut count = 0;
        self.walk(|m| {
            let backing = m.backing()?;
            if m.memory == Memory::Device && m.access == LeafAccess::ReadExecute {
                return Err(Error::Descriptor);
            }
            let mut i = 0;
            self.walk(|other| {
                if i < count
                    && (m.virtual_pages.intersects(other.virtual_pages)
                        || backing.intersects(other.backing()?))
                {
                    return Err(Error::Overlap);
                }
                i += 1;
                Ok(())
            })?;
            count += 1;
            Ok(())
        })
    }

    /// Reject any Shared alias of material reserved for independently
    /// controlled Private permissions, including sparse Direct and Slot pages.
    pub fn exclude_backing(&self, physical: Pages) -> Result<(), Error> {
        self.walk(|mapping| {
            if mapping.backing()?.intersects(physical) {
                return Err(Error::Overlap);
            }
            Ok(())
        })
    }

    /// Verify the complete fixed trampoline closure, including data and
    /// entry records, against the exact addresses, attributes and rights.
    pub fn continuity(&self, dependencies: &[Mapping]) -> Result<(), Error> {
        if !dependencies
            .iter()
            .any(|m| m.access == LeafAccess::ReadExecute)
        {
            return Err(Error::Continuity);
        }
        for d in dependencies {
            if !self.input.fixed.iter().any(|m| {
                m.virtual_pages.contains(d.virtual_pages)
                    && m.physical
                        .checked_add(d.virtual_pages.start - m.virtual_pages.start)
                        == Some(d.physical)
                    && m.access == d.access
                    && m.memory == d.memory
            }) {
                return Err(Error::Continuity);
            }
        }
        Ok(())
    }

    /// Preflight every base-page descriptor before touching a real table.
    /// On a sink error the caller retains its original, unpublished tree.
    pub fn populate<E>(
        &self,
        format: InternalFormat,
        mut map: impl FnMut(InternalAddress, PhysicalAddress, LeafAccess, Memory) -> Result<(), E>,
    ) -> Result<(), BuildError<E>> {
        if !self.input.shared.canonical(format) {
            return Err(BuildError::Plan(Error::Address));
        }
        self.walk(|m| m.validate(format))
            .map_err(BuildError::Plan)?;
        let mut failure = None;
        let result = self.walk(|m| {
            for offset in (0..m.virtual_pages.bytes()).step_by(PAGE_BYTES as usize) {
                if let Err(e) = map(
                    InternalAddress::new(m.virtual_pages.start + offset as u64),
                    PhysicalAddress::new(m.physical + offset as u64),
                    m.access,
                    m.memory,
                ) {
                    failure = Some(e);
                    return Err(Error::Descriptor);
                }
            }
            Ok(())
        });
        if let Some(e) = failure {
            return Err(BuildError::Table(e));
        }
        result.map_err(BuildError::Plan)
    }

    /// Return the end of a conflicting exclusion for monotone first fit.
    pub fn conflict(&self, range: InternalRange) -> Option<u128> {
        let start = range.start().get();
        let end = u128::from(range.end().get());
        if start < self.input.private.start.max(PAGE_BYTES) {
            return Some(self.input.private.start.max(PAGE_BYTES).into());
        }
        if end > self.input.private.end {
            return Some(TOP);
        }
        self.input
            .blocked()
            .filter(|p| u128::from(start) < p.end && u128::from(p.start) < end)
            .map(|p| p.end)
            .max()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum BuildError<E> {
    Plan(Error),
    Table(E),
}
