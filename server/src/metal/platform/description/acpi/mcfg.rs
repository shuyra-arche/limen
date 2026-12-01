//! One function in the PCI firmware allocation of an ECAM aperture.
use super::{Error, Table, field};
use limen_treaty::model::{ByteLength, PhysicalAddress, PhysicalRange};

const BUS_BYTES: u64 = 1 << 20;
const PAGE: u64 = 4096;

fn allocation(entry: &[u8]) -> Result<(u16, u8, u8, PhysicalRange), Error> {
    // MCFG addresses bus zero even for allocations starting at a later bus.
    let base = u64::from_le_bytes(field(entry, 0));
    let segment = u16::from_le_bytes(field(entry, 8));
    let first = entry[10];
    let last = entry[11];
    if base == 0 || !base.is_multiple_of(BUS_BYTES) || first > last || entry[12..] != [0; 4] {
        return Err(Error::InvalidRecord);
    }
    let start = base
        .checked_add(u64::from(first) * BUS_BYTES)
        .ok_or(Error::InvalidAddress)?;
    let bytes = (1 + u64::from(last) - u64::from(first)) * BUS_BYTES;
    let physical = PhysicalAddress::new(start)
        .range(ByteLength::new(bytes))
        .ok_or(Error::InvalidAddress)?;
    Ok((segment, first, last, physical))
}

fn function_in(bytes: &[u8], segment: u16, rid: u16) -> Result<Option<PhysicalRange>, Error> {
    let entries = bytes.get(44..).ok_or(Error::InvalidLength)?;
    if entries.is_empty() || !entries.len().is_multiple_of(16) {
        return Err(Error::InvalidLength);
    }
    if bytes[36..44] != [0; 8] {
        return Err(Error::InvalidRecord);
    }
    let bus = (rid >> 8) as u8;
    let mut selected = None;
    for (i, entry) in entries.chunks_exact(16).enumerate() {
        let (group, first, last, physical) = allocation(entry)?;
        if group == segment && (first..=last).contains(&bus) {
            if selected.is_some() {
                return Err(Error::DuplicateRecord);
            }
            let offset = u64::from(bus - first) * BUS_BYTES + u64::from(rid & 255) * PAGE;
            let start = physical.start().get() + offset;
            let function = PhysicalAddress::new(start)
                .range(ByteLength::new(PAGE))
                .ok_or(Error::InvalidAddress)?;
            selected = Some((i, function));
        }
    }
    let Some((index, function)) = selected else {
        return Ok(None);
    };
    for (i, entry) in entries.chunks_exact(16).enumerate() {
        if i != index && allocation(entry)?.3.overlaps(function) {
            return Err(Error::Overlap);
        }
    }
    Ok(Some(function))
}

pub(in crate::metal::platform::description) fn function(
    table: Table<'_>,
    segment: u16,
    rid: u16,
) -> Result<Option<PhysicalRange>, Error> {
    function_in(table.bytes(), segment, rid)
}
