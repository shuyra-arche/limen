//! Count each table prefix once within one actual tree. Inherited branches
//! are reserved by the caller and do not allocate duplicate descendants.
use super::super::{
    descriptor::{LEVEL_BITS, PAGE_SHIFT},
    format::MAX_LEVELS,
};
use super::{Error, InternalAddress, InternalFormat, Mapping, Pages, PhysicalAddress, Plan, Q};

/// One base-page path in the supplied native format. Index zero is the leaf.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Path {
    address: u64,
    indices: [usize; MAX_LEVELS],
    levels: usize,
}
impl Path {
    pub fn new(format: InternalFormat, address: InternalAddress) -> Result<Self, Error> {
        let levels = format.levels();
        let indices = format.indices(address, levels - 1).ok_or(Error::Address)?;
        Ok(Self {
            address: address.get(),
            indices,
            levels,
        })
    }
    pub fn indices(&self) -> &[usize] {
        &self.indices[..self.levels]
    }
    /// Page-aligned representative address of this table. The root of
    /// each separately budgeted tree has just one identity.
    pub fn base(&self, level: usize) -> Option<u64> {
        if level >= self.levels {
            return None;
        }
        if level + 1 == self.levels {
            return Some(0);
        }
        Some(self.address & !(coverage(level) - 1))
    }
}

fn coverage(level: usize) -> u64 {
    1u64 << (PAGE_SHIFT + LEVEL_BITS * (level as u32 + 1))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Budget {
    nodes: [u64; MAX_LEVELS],
    levels: usize,
    leaves: u64,
}
impl Budget {
    pub fn levels(&self) -> &[u64] {
        &self.nodes[..self.levels]
    }
    pub fn nodes(&self) -> u64 {
        self.levels().iter().sum()
    }
    pub fn edges(&self) -> u64 {
        self.nodes() - 1
    }
    pub fn leaves(&self) -> u64 {
        self.leaves
    }
}

impl Plan<'_> {
    /// Replay a finite set of disjoint segments in address order with
    /// constant workspace. An empty reservation contributes no leaf.
    pub fn budget(&self, format: InternalFormat) -> Result<Budget, Error> {
        if !self.input.shared.canonical(format) {
            return Err(Error::Address);
        }
        let levels = format.levels();
        let mut result = Budget {
            nodes: [0; MAX_LEVELS],
            levels,
            leaves: 0,
        };
        result.nodes[levels - 1] = 1;
        let mut cursor = 0u128;
        let mut previous = [None; MAX_LEVELS];
        loop {
            let mut next: Option<Mapping> = None;
            self.walk(|m| {
                if u128::from(m.virtual_pages.start) >= cursor
                    && next.is_none_or(|n| m.virtual_pages.start < n.virtual_pages.start)
                {
                    next = Some(m);
                }
                Ok(())
            })?;
            let Some(m) = next else { return Ok(result) };
            let Pages { start, end } = m.virtual_pages;
            if !m.virtual_pages.canonical(format) {
                return Err(Error::Address);
            }
            let first = Path::new(format, InternalAddress::new(start))?;
            let last = Path::new(format, InternalAddress::new((end - 1) as u64))?;
            // Endpoint checks qualify the interval for sizing. populate
            // still verifies every actual descriptor before emission.
            for physical in [m.physical, (m.backing()?.end - Q) as u64] {
                format
                    .leaf(PhysicalAddress::new(physical), 0, m.access, m.memory)
                    .ok_or(Error::Descriptor)?;
            }
            for (level, prior) in previous[..levels - 1].iter_mut().enumerate() {
                let low = first.base(level).ok_or(Error::Address)?;
                let high = last.base(level).ok_or(Error::Address)?;
                result.nodes[level] +=
                    (high - low) / coverage(level) + u64::from(*prior != Some(low));
                *prior = Some(high);
            }
            result.leaves += (m.virtual_pages.bytes() / Q) as u64;
            cursor = end;
        }
    }
}

impl Plan<'_> {
    /// Visit one representative per occupied base table of each segment.
    /// Adjacent segments can share a table. The receiving directory merges
    /// such prefixes with its private and inherited geometry.
    pub fn prefixes(
        &self,
        format: InternalFormat,
        mut reserve: impl FnMut(InternalAddress) -> bool,
    ) -> Result<(), Error> {
        self.budget(format)?;
        self.walk(|mapping| mapping.prefixes(&mut reserve))
    }
}

impl Mapping {
    /// Visit one occupied address per leaf table without walking holes.
    pub fn prefixes(self, mut reserve: impl FnMut(InternalAddress) -> bool) -> Result<(), Error> {
        let pages = self.virtual_pages;
        let mut address = u128::from(pages.start);
        while address < pages.end {
            if !reserve(InternalAddress::new(address as u64)) {
                return Err(Error::Capacity);
            }
            address = (address + Q).next_multiple_of(u128::from(coverage(0)));
        }
        Ok(())
    }
}
