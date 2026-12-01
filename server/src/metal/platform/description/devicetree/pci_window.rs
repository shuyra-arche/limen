//! CPU access to a host's non-prefetchable, 32-bit PCI memory aperture.
use super::{Error, Node, NodeId, pci::enabled_path, registers::Cells};
use limen_treaty::model::{ByteLength, ExternalAddress, ExternalRange, PhysicalRange};

/// One unambiguous fixed window in a retained PCI host description. This is
/// an address relation. The consumer must independently retain the host
/// configuration, the function's BAR and permission for its device accesses.
#[derive(Clone, Copy, Debug)]
pub struct PciMemoryWindow<'a> {
    host: NodeId<'a>,
    bus: ExternalRange,
    physical: PhysicalRange,
}

impl<'a> PciMemoryWindow<'a> {
    pub fn host(&self) -> NodeId<'a> {
        self.host
    }
    pub fn bus(&self) -> ExternalRange {
        self.bus
    }

    pub fn resolve(&self, range: ExternalRange) -> Result<PhysicalRange, Error> {
        if !self.bus.covers(range) {
            return Err(Error::Range);
        }
        let offset = range
            .start()
            .distance(self.bus.start())
            .ok_or(Error::Range)?;
        self.physical
            .start()
            .advance(offset)
            .and_then(|p| p.range(range.length()))
            .ok_or(Error::Range)
    }

    pub fn locate(&self, range: PhysicalRange) -> Result<ExternalRange, Error> {
        if !self.physical.covers(range) {
            return Err(Error::Range);
        }
        let offset = range
            .start()
            .distance(self.physical.start())
            .ok_or(Error::Range)?;
        self.bus
            .start()
            .advance(offset)
            .and_then(|p| p.range(range.length()))
            .ok_or(Error::Range)
    }
}

impl<'a> Node<'_, 'a> {
    /// Qualify the sole non-prefetchable 32-bit memory window of this generic
    /// ECAM host. Check every sibling window for aliases in both directions.
    pub fn pci_memory_window(&self) -> Result<PciMemoryWindow<'a>, Error> {
        if self.string(b"device_type")? != Some(b"pci")
            || !self.compatible(b"pci-host-ecam-generic")?
            || !enabled_path(*self)?
            || self.address_cells()? != 3
            || self.size_cells()? != 2
        {
            return Err(Error::Unsupported);
        }
        let parent = self.parent()?.ok_or(Error::Missing)?;
        let cells = Cells::read(&parent)?;
        let bytes = self.property(b"ranges")?.ok_or(Error::Missing)?;
        let stride = (3 + cells.address + 2) * 4;
        let tuples = bytes.chunks_exact(stride);
        if !tuples.remainder().is_empty() {
            return Err(Error::Format);
        }
        let decode = |tuple: &[u8]| {
            let flags = u32::from_be_bytes(tuple[..4].try_into().expect("flag cell"));
            let space = flags & 0x0300_0000;
            if flags & !0x4300_0000 != 0 || space == 0 || flags == 0x4100_0000 {
                return Err(Error::Unsupported);
            }
            let (addresses, length) = tuple.split_at(stride - 8);
            let size = ByteLength::new(super::registers::number(length));
            let bus = ExternalAddress::new(super::registers::number(&addresses[4..12]))
                .range(size)
                .ok_or(Error::Range)?;
            if space != 0x0300_0000 && bus.end().get() > 1u64 << 32 {
                return Err(Error::Range);
            }
            let physical =
                parent.resolve_child_range(super::registers::number(&addresses[12..]), size)?;
            Ok((flags, bus, physical))
        };
        let mut selected = None;
        for tuple in tuples.clone() {
            let (flags, bus, physical) = decode(tuple)?;
            if flags == 0x0200_0000 && selected.replace((bus, physical)).is_some() {
                return Err(Error::Conflict);
            }
        }
        let (bus, physical) = selected.ok_or(Error::Missing)?;
        for tuple in tuples {
            let (flags, other_bus, other_physical) = decode(tuple)?;
            if flags != 0x0200_0000
                && (physical.overlaps(other_physical)
                    || (flags != 0x0100_0000 && bus.overlaps(other_bus)))
            {
                return Err(Error::Conflict);
            }
        }
        Ok(PciMemoryWindow {
            host: self.id(),
            bus,
            physical,
        })
    }
}
