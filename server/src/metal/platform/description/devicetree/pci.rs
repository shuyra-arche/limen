//! PCI requester routes in a retained firmware description.
use super::{Error, Node, NodeId, cell};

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

impl<'a> Node<'_, 'a> {
    /// Resolve one PCI host's one-cell IOMMU map. An absent map or an unmatched
    /// requester yields no route. An observation confers no device authority.
    pub fn pci_iommu_route(&self, requester: u16) -> Result<Option<PciIommuRoute<'a>>, Error> {
        if self.string(b"device_type")? != Some(b"pci") {
            return Err(Error::Unsupported);
        }
        require_enabled_path(*self)?;
        let Some(map) = self.property(b"iommu-map")? else {
            return Ok(None);
        };
        let mask = cell(self.property(b"iommu-map-mask")?)?.unwrap_or(u32::MAX) as u16;
        let masked = u32::from(requester & mask);
        let (entries, trailing) = map.as_chunks::<16>();
        if entries.is_empty() || !trailing.is_empty() {
            return Err(Error::Format);
        }
        let mut route = None;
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
            if let Some(offset) = masked.checked_sub(base).filter(|offset| *offset <= last) {
                if route.is_some() {
                    return Err(Error::Conflict);
                }
                require_enabled_path(controller)?;
                route = Some(PciIommuRoute {
                    host: self.id(),
                    requester,
                    mask,
                    controller: controller.id(),
                    input: input + offset,
                });
            }
        }
        Ok(route)
    }
}

fn require_enabled_path(mut node: Node<'_, '_>) -> Result<(), Error> {
    loop {
        if !node.enabled()? {
            return Err(Error::Unsupported);
        }
        match node.parent()? {
            Some(parent) => node = parent,
            None => return Ok(()),
        }
    }
}
