//! Inbound DMA for the one RV64 virt/GPEX EDU verification machine.
use limen_server::metal::platform::description::treaty::devicetree::{DeviceTree, Error, Node};
use limen_treaty::model::{ExternalAddress, ExternalRange, PhysicalAddress, PhysicalRange};

/// The fixture supplies QEMU virt with a root-bus EDU, no IOMMU and a known
/// EDU dma_mask. The caller retains the Cell, the endpoint and its controls.
/// Only the owned interval may be exposed to the command owner.
pub fn inbound<'tree, 'dt>(
    tree: &'tree DeviceTree<'dt>,
    requester: u16,
    owned: PhysicalRange,
    mask: u32,
) -> Result<(Node<'tree, 'dt>, ExternalRange), Error> {
    let root = tree.find_path(b"/")?.ok_or(Error::Missing)?;
    let soc = tree.find_path(b"/soc")?.ok_or(Error::Missing)?;
    let host = tree
        .find_path(b"/soc/pci@30000000")?
        .ok_or(Error::Missing)?;
    if !root.compatible(b"riscv-virtio")?
        || root.string(b"model")? != Some(b"riscv-virtio,qemu")
        || !soc.compatible(b"simple-bus")?
        || soc.property(b"ranges")? != Some(&[])
        || !host.compatible(b"pci-host-ecam-generic")?
        || host.property(b"linux,pci-domain")? != Some(&0_u32.to_be_bytes())
        || host.property(b"dma-coherent")? != Some(&[])
        || requester != 6 << 3
    {
        return Err(Error::Unsupported);
    }
    for node in [root, soc, host] {
        if !node.enabled()? {
            return Err(Error::Unsupported);
        }
        for property in [
            b"dma-ranges".as_slice(),
            b"dma-noncoherent",
            b"iommu-map",
            b"iommu-map-mask",
            b"iommus",
        ] {
            if node.property(property)?.is_some() {
                return Err(Error::Unsupported);
            }
        }
    }
    if host.register(0)?.start().get() != 0x3000_0000 {
        return Err(Error::Unsupported);
    }
    host.pci_ecam_function(requester)?;
    let mut ram = None;
    for node in tree.nodes() {
        if !node.enabled()? {
            continue;
        }
        if node.property(b"#iommu-cells")?.is_some()
            || (node.id() != host.id() && node.compatible(b"pci-host-ecam-generic")?)
        {
            return Err(Error::Unsupported);
        }
        if node.string(b"device_type")? == Some(b"memory") {
            if node.parent_id() != Some(root.id()) {
                return Err(Error::Unsupported);
            }
            for range in node.registers()? {
                let range = range?;
                if range.overlaps(owned) && ram.replace(range).is_some() {
                    return Err(Error::Conflict);
                }
            }
        }
    }
    let ram = ram.ok_or(Error::Range)?;
    if !ram.covers(owned) || mask == 0 || !(u64::from(mask) + 1).is_power_of_two() {
        return Err(Error::Range);
    }
    // QEMU hw/riscv/virt.c installs DRAM in system memory at VIRT_DRAM.
    // hw/pci/pci.c::pci_device_iommu_address_space selects address_space_memory
    // for this root bus. PCI outbound BAR ranges describe the reverse direction.
    let dram = PhysicalAddress::new(0x8000_0000);
    let offset = owned.start().distance(dram).ok_or(Error::Range)?;
    let bus = ExternalAddress::new(0x8000_0000)
        .advance(offset)
        .and_then(|start| start.range(owned.length()))
        .ok_or(Error::Range)?;
    if bus.end().get() > u64::from(mask) + 1 {
        return Err(Error::Range);
    }
    Ok((host, bus))
}
