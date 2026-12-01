//! PCI requester routes in a retained firmware description.
use super::{Error, Node, NodeId, cell};
use limen_treaty::model::{ByteLength, PhysicalRange};

/// The host and controller identities belong to the same immutable tree.
/// The effective mask may make several requesters share the same input.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PciIommuRoute<'a> {
    pub host: NodeId<'a>,
    pub requester: u16,
    pub mask: u16,
    pub controller: NodeId<'a>,
    pub input: u32,
}

struct MapEntry<'tree, 'a> {
    mask: u16,
    base: u32,
    controller: Node<'tree, 'a>,
    input: u32,
    last_offset: u32,
}

impl<'tree, 'a> Node<'tree, 'a> {
    /// Resolve a generic ECAM function against this host's declared bus range
    /// and translated register aperture. Each bus occupies 1 MiB.
    pub fn pci_ecam_function(&self, requester: u16) -> Result<PhysicalRange, Error> {
        if self.string(b"device_type")? != Some(b"pci")
            || !self.compatible(b"pci-host-ecam-generic")?
            || !enabled_path(*self)?
        {
            return Err(Error::Unsupported);
        }
        let buses = self.property(b"bus-range")?.ok_or(Error::Missing)?;
        let ([first, last], []) = buses.as_chunks::<4>() else {
            return Err(Error::Format);
        };
        let first = u32::from_be_bytes(*first);
        let last = u32::from_be_bytes(*last);
        let bus = u32::from(requester >> 8);
        if last > 255 || !(first..=last).contains(&bus) {
            return Err(Error::Range);
        }
        let aperture = self.register(0)?;
        let offset = u64::from(u32::from(requester) - (first << 8)) << 12;
        let page = aperture
            .start()
            .advance(ByteLength::new(offset))
            .and_then(|start| start.range(ByteLength::new(4096)))
            .ok_or(Error::Range)?;
        if !aperture.covers(page) || !page.start().get().is_multiple_of(4096) {
            return Err(Error::Range);
        }
        Ok(page)
    }

    /// Resolve one PCI host's one-cell IOMMU map. An absent map or an unmatched
    /// requester yields no route. An observation confers no device authority.
    pub fn pci_iommu_route(&self, requester: u16) -> Result<Option<PciIommuRoute<'a>>, Error> {
        if self.string(b"device_type")? != Some(b"pci") {
            return Err(Error::Unsupported);
        }
        if !enabled_path(*self)? {
            return Err(Error::Unsupported);
        }
        let mut route = None;
        self.visit_pci_map(|entry| {
            let masked = u32::from(requester & entry.mask);
            if let Some(offset) = masked
                .checked_sub(entry.base)
                .filter(|offset| *offset <= entry.last_offset)
            {
                if route.is_some() {
                    return Err(Error::Conflict);
                }
                if !enabled_path(entry.controller)? {
                    return Err(Error::Unsupported);
                }
                route = Some(PciIommuRoute {
                    host: self.id(),
                    requester,
                    mask: entry.mask,
                    controller: entry.controller.id(),
                    input: entry.input + offset,
                });
            }
            Ok(())
        })?;
        Ok(route)
    }

    /// Resolve the source and exclude other RIDs reaching its controller node
    /// and input through the enabled PCI maps in this tree. An incomplete map
    /// description or an alias prevents singleton admission. The full 16-bit
    /// RID space is considered even if some functions are currently absent.
    /// This observation alone proves neither physical isolation nor ownership.
    pub fn pci_singleton_iommu_route(
        &self,
        requester: u16,
    ) -> Result<Option<PciIommuRoute<'a>>, Error> {
        let Some(route) = self.pci_iommu_route(requester)? else {
            return Ok(None);
        };
        if route.mask != u16::MAX {
            return Err(Error::Conflict);
        }
        for host in self.tree.nodes() {
            if host.string(b"device_type")? != Some(b"pci") || !enabled_path(host)? {
                continue;
            }
            let present = host.visit_pci_map(|entry| {
                if entry.controller.id() != route.controller {
                    return Ok(());
                }
                if let Some(offset) = route
                    .input
                    .checked_sub(entry.input)
                    .filter(|offset| *offset <= entry.last_offset)
                {
                    let rid = (entry.base + offset) as u16;
                    // A sparse mask can make an interior map coordinate
                    // unreachable. Every reachable one has a raw preimage.
                    if rid & entry.mask == rid && (host.id() != route.host || rid != requester) {
                        return Err(Error::Conflict);
                    }
                }
                Ok(())
            })?;
            if !present {
                return Err(Error::Missing);
            }
        }
        Ok(Some(route))
    }

    fn visit_pci_map(
        &self,
        mut visit: impl FnMut(MapEntry<'tree, 'a>) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        let Some(map) = self.property(b"iommu-map")? else {
            return Ok(false);
        };
        let mask = cell(self.property(b"iommu-map-mask")?)?.unwrap_or(u32::MAX) as u16;
        let (entries, trailing) = map.as_chunks::<16>();
        if entries.is_empty() || !trailing.is_empty() {
            return Err(Error::Format);
        }
        let mut previous = None;
        for entry in entries {
            let [base, handle, input, length] = entry
                .as_chunks::<4>()
                .0
                .first_chunk::<4>()
                .expect("four cells")
                .map(u32::from_be_bytes);
            let last = length.checked_sub(1).ok_or(Error::Range)?;
            if base & !u32::from(mask) != 0 || last > u32::from(u16::MAX) - base {
                return Err(Error::Range);
            }
            input.checked_add(last).ok_or(Error::Range)?;
            let controller = match previous {
                Some((cached, node)) if cached == handle => node,
                _ => {
                    let node = self.tree.phandle(handle)?.ok_or(Error::Missing)?;
                    if node.id() == self.id() {
                        return Err(Error::Conflict);
                    }
                    if cell(node.property(b"#iommu-cells")?)? != Some(1) {
                        return Err(Error::Unsupported);
                    }
                    previous = Some((handle, node));
                    node
                }
            };
            visit(MapEntry {
                mask,
                base,
                controller,
                input,
                last_offset: last,
            })?;
        }
        Ok(true)
    }
}

pub(super) fn enabled_path(mut node: Node<'_, '_>) -> Result<bool, Error> {
    loop {
        if !node.enabled()? {
            return Ok(false);
        }
        match node.parent()? {
            Some(parent) => node = parent,
            None => return Ok(true),
        }
    }
}
