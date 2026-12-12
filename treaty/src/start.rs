//! Canonical Start v2 wire description. Decoding does not install capabilities
//! or attest a Route/Receipt pair; the receiver must check its real authority.

use core::ops::Range;

const MAGIC: &[u8; 8] = b"SHYRSTRT";
const HEADER: usize = 80;
const WORD: usize = 8;
const ROUTE: usize = 56;
const MAX_HANDLES: usize = 16384;
const MAX_ROUTES: usize = 32;
const MAX_BYTES: usize = 1048576;
pub const PROFILE: u64 = 0x8004;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Header,
    Length,
    Capacity,
    Workspace,
    Field,
    Duplicate,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RouteClass {
    Business = 1,
    Control = 2,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RouteDescription {
    pub contract: u64,
    pub major: u16,
    pub minor: u16,
    pub class: RouteClass,
    pub identity: [u64; 2],
    pub route: u64,
    pub receipt: u64,
}

impl RouteDescription {
    fn read(bytes: &[u8]) -> Result<Self, Error> {
        let version = word(bytes, 1);
        if version >> 32 != 0 {
            return Err(Error::Field);
        }
        let class = match word(bytes, 2) {
            1 => RouteClass::Business,
            2 => RouteClass::Control,
            _ => return Err(Error::Field),
        };
        Ok(Self {
            contract: word(bytes, 0),
            major: (version >> 16) as u16,
            minor: version as u16,
            class,
            identity: [word(bytes, 3), word(bytes, 4)],
            route: word(bytes, 5),
            receipt: word(bytes, 6),
        })
    }

    fn write(self, bytes: &mut [u8]) {
        let values = [
            self.contract,
            (u64::from(self.major) << 16) | u64::from(self.minor),
            self.class as u64,
            self.identity[0],
            self.identity[1],
            self.route,
            self.receipt,
        ];
        for (field, value) in bytes.chunks_exact_mut(WORD).zip(values) {
            field.copy_from_slice(&value.to_le_bytes());
        }
    }
}

/// Scratch belongs to the original caller, separate from the wire bytes.
/// The handle area needs H + 2R words and the identity area needs R
/// pairs. Only the used prefixes are written and sorted.
pub struct Workspace<'a> {
    pub handles: &'a mut [u64],
    pub identities: &'a mut [[u64; 2]],
}

struct Layout {
    handles: Range<usize>,
    routes: Range<usize>,
    arguments: Range<usize>,
    total: usize,
}

impl Layout {
    fn select(handles: usize, routes: usize, arguments: usize) -> Result<Self, Error> {
        if handles > MAX_HANDLES || routes > MAX_ROUTES || arguments > MAX_BYTES {
            return Err(Error::Capacity);
        }
        let handles_end = HEADER
            .checked_add(handles.checked_mul(WORD).ok_or(Error::Length)?)
            .ok_or(Error::Length)?;
        let routes_end = handles_end
            .checked_add(routes.checked_mul(ROUTE).ok_or(Error::Length)?)
            .ok_or(Error::Length)?;
        let arguments_end = routes_end.checked_add(arguments).ok_or(Error::Length)?;
        let total = arguments_end.checked_add(WORD - 1).ok_or(Error::Length)? & !(WORD - 1);
        if total > MAX_BYTES {
            return Err(Error::Capacity);
        }
        Ok(Self {
            handles: HEADER..handles_end,
            routes: handles_end..routes_end,
            arguments: routes_end..arguments_end,
            total,
        })
    }
}

/// A stable borrow of the entire, already-qualified descriptor.
pub struct Start<'a> {
    handles: &'a [u8],
    routes: &'a [u8],
    arguments: &'a [u8],
    clock_domain: u64,
}

impl<'a> Start<'a> {
    pub fn read(bytes: &'a [u8], workspace: Workspace<'_>) -> Result<Self, Error> {
        if bytes.len() < HEADER
            || &bytes[..WORD] != MAGIC
            || word(bytes, 1) != 2
            || word(bytes, 3) != PROFILE
            || word(bytes, 8) != 0
            || word(bytes, 9) != 0
        {
            return Err(Error::Header);
        }
        let count = |slot| usize::try_from(word(bytes, slot)).map_err(|_| Error::Capacity);
        let (handles, routes) = (count(5)?, count(6)?);
        let layout = Layout::select(handles, routes, count(7)?)?;
        if layout.total != bytes.len()
            || word(bytes, 2) != layout.total as u64
            || bytes[layout.arguments.end..].iter().any(|byte| *byte != 0)
        {
            return Err(Error::Length);
        }
        let start = Self {
            handles: &bytes[layout.handles],
            routes: &bytes[layout.routes],
            arguments: &bytes[layout.arguments],
            clock_domain: word(bytes, 4),
        };
        check(
            start.clock_domain,
            handles,
            routes,
            start.handles(),
            start.routes.chunks_exact(ROUTE).map(RouteDescription::read),
            workspace,
        )?;
        Ok(start)
    }

    pub fn clock_domain(&self) -> u64 {
        self.clock_domain
    }

    pub fn handles(&self) -> impl ExactSizeIterator<Item = u64> + '_ {
        self.handles.chunks_exact(WORD).map(|bytes| word(bytes, 0))
    }

    pub fn routes(&self) -> impl ExactSizeIterator<Item = RouteDescription> + '_ {
        self.routes
            .chunks_exact(ROUTE)
            .map(|route| RouteDescription::read(route).expect("qualified wire route"))
    }

    pub fn arguments(&self) -> &'a [u8] {
        self.arguments
    }
}

/// Data supplied by the original founding owner. Values here describe the
/// authorities that have been arranged; the encoder cannot confer them.
pub struct Description<'a> {
    pub clock_domain: u64,
    pub handles: &'a [u64],
    pub routes: &'a [RouteDescription],
    pub arguments: &'a [u8],
}

/// Size a Start before issuing its handles or opening any routes.
pub fn encoded_len(handles: usize, routes: usize, arguments: usize) -> Result<usize, Error> {
    Ok(Layout::select(handles, routes, arguments)?.total)
}

impl Description<'_> {
    /// Size the original wire storage before allocating or publishing it.
    pub fn encoded_len(&self) -> Result<usize, Error> {
        encoded_len(self.handles.len(), self.routes.len(), self.arguments.len())
    }

    /// Write only after validating the input, capacity and uniqueness.
    /// The caller separately establishes a readonly/nonexecutable mapping
    /// and eliminates writable aliases before making this block visible.
    /// Clear any unused bytes in the last mapped page before publication.
    pub fn write(&self, bytes: &mut [u8], workspace: Workspace<'_>) -> Result<usize, Error> {
        let layout = Layout::select(self.handles.len(), self.routes.len(), self.arguments.len())?;
        let output = bytes.get_mut(..layout.total).ok_or(Error::Capacity)?;
        check(
            self.clock_domain,
            self.handles.len(),
            self.routes.len(),
            self.handles.iter().copied(),
            self.routes.iter().copied().map(Ok),
            workspace,
        )?;
        output.fill(0);
        output[..WORD].copy_from_slice(MAGIC);
        let header = [
            2,
            layout.total as u64,
            PROFILE,
            self.clock_domain,
            self.handles.len() as u64,
            self.routes.len() as u64,
            self.arguments.len() as u64,
        ];
        for (field, value) in output[WORD..HEADER].chunks_exact_mut(WORD).zip(header) {
            field.copy_from_slice(&value.to_le_bytes());
        }
        for (field, value) in output[layout.handles]
            .chunks_exact_mut(WORD)
            .zip(self.handles)
        {
            field.copy_from_slice(&value.to_le_bytes());
        }
        for (record, route) in output[layout.routes]
            .chunks_exact_mut(ROUTE)
            .zip(self.routes)
        {
            route.write(record);
        }
        output[layout.arguments].copy_from_slice(self.arguments);
        Ok(layout.total)
    }
}

fn check(
    clock_domain: u64,
    count: usize,
    route_count: usize,
    handles: impl Iterator<Item = u64>,
    routes: impl Iterator<Item = Result<RouteDescription, Error>>,
    workspace: Workspace<'_>,
) -> Result<(), Error> {
    if clock_domain == 0 {
        return Err(Error::Field);
    }
    // Both counts and their sums were bounded by the wire layout first.
    let handles_out = workspace
        .handles
        .get_mut(..count + 2 * route_count)
        .ok_or(Error::Workspace)?;
    let identities_out = workspace
        .identities
        .get_mut(..route_count)
        .ok_or(Error::Workspace)?;
    for (slot, handle) in handles_out[..count].iter_mut().zip(handles) {
        *slot = handle;
    }
    for (index, route) in routes.enumerate() {
        let route = route?;
        if route.contract == 0 || route.major == 0 || route.identity == [0, 0] {
            return Err(Error::Field);
        }
        identities_out[index] = route.identity;
        handles_out[count + 2 * index] = route.route;
        handles_out[count + 2 * index + 1] = route.receipt;
    }
    if handles_out.contains(&0) {
        return Err(Error::Field);
    }
    handles_out.sort_unstable();
    identities_out.sort_unstable();
    if handles_out.windows(2).any(|pair| pair[0] == pair[1])
        || identities_out.windows(2).any(|pair| pair[0] == pair[1])
    {
        return Err(Error::Duplicate);
    }
    Ok(())
}

fn word(bytes: &[u8], index: usize) -> u64 {
    let offset = index * WORD;
    u64::from_le_bytes(bytes[offset..offset + WORD].try_into().unwrap())
}
