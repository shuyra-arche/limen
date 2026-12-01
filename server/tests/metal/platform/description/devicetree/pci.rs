use super::{DeviceTree, Error, Fixture};

fn firmware(map: Option<&[u32]>, mask: Option<&[u32]>, cells: u32, status: &[u8]) -> Vec<u8> {
    let mut f = Fixture::root();
    f.node(b"pci");
    f.property(b"device_type", b"pci\0");
    if let Some(map) = map {
        f.cells(b"iommu-map", map);
    }
    if let Some(mask) = mask {
        f.cells(b"iommu-map-mask", mask);
    }
    f.end();
    f.node(b"iommu-a");
    f.cells(b"phandle", &[1]);
    f.cells(b"#iommu-cells", &[1]);
    f.end();
    f.node(b"bus");
    f.property(b"status", status);
    f.node(b"iommu-b");
    f.cells(b"phandle", &[2]);
    f.cells(b"#iommu-cells", &[cells]);
    f.end();
    f.end();
    f.finish()
}

#[test]
fn routes_preserve_source_mask_aliases_and_controller_namespace() {
    let map = [0x10, 1, 0x100, 8, 0x18, 2, 0x100, 8];
    let bytes = firmware(Some(&map), Some(&[0xff]), 1, b"okay\0");
    let tree = DeviceTree::new(&bytes).unwrap();
    let host = tree.find_path(b"/pci").unwrap().unwrap();
    let a = host.pci_iommu_route(0x211).unwrap().unwrap();
    let alias = host.pci_iommu_route(0x311).unwrap().unwrap();
    let b = host.pci_iommu_route(0x619).unwrap().unwrap();
    assert_eq!(
        (a.host, a.requester, a.mask, a.input),
        (host.id(), 0x211, 0xff, 0x101)
    );
    assert_eq!(
        (alias.controller, alias.input, alias.requester),
        (a.controller, a.input, 0x311)
    );
    assert_eq!(a.controller, tree.phandle(1).unwrap().unwrap().id());
    assert_eq!(
        (b.controller, b.input),
        (tree.phandle(2).unwrap().unwrap().id(), a.input)
    );
    assert_ne!(a.controller, b.controller);
    assert_eq!(host.pci_iommu_route(0x20), Ok(None));
}

#[test]
fn validates_the_entire_map_and_keeps_native_limits_inclusive() {
    let resolve = |map: Option<&[u32]>, mask: Option<&[u32]>, cells, status: &[u8], rid| {
        let bytes = firmware(map, mask, cells, status);
        let tree = DeviceTree::new(&bytes).unwrap();
        tree.find_path(b"/pci")
            .unwrap()
            .unwrap()
            .pci_iommu_route(rid)
            .map(|route| route.map(|r| (r.mask, r.input)))
    };
    let ok = b"okay\0";
    assert_eq!(resolve(None, None, 1, ok, 0), Ok(None));
    assert_eq!(
        resolve(Some(&[65535, 1, u32::MAX, 1]), None, 1, ok, 65535),
        Ok(Some((u16::MAX, u32::MAX)))
    );
    for (map, error) in [
        (&[][..], Error::Format),
        (&[0, 1, 0, 1, 0], Error::Format),
        (&[0, 1, 0, 2, 1, 2, 9, 2], Error::Conflict),
        (&[0, 1, 0, 2, 5, 3, 0, 1], Error::Missing),
        (&[0, 1, 0, 0], Error::Range),
        (&[65535, 1, 0, 2], Error::Range),
        (&[65536, 1, 0, 1], Error::Range),
        (&[0, 1, u32::MAX, 2], Error::Range),
    ] {
        assert_eq!(resolve(Some(map), None, 1, ok, 1), Err(error));
    }
    assert_eq!(
        resolve(Some(&[0x10, 1, 0, 1]), Some(&[0xf]), 1, ok, 0),
        Err(Error::Range)
    );
    assert_eq!(
        resolve(Some(&[0, 1, 0, 1]), Some(&[0, 0]), 1, ok, 0),
        Err(Error::Format)
    );
    assert_eq!(
        resolve(Some(&[0, 1, 0, 1, 1, 2, 0, 1]), None, 2, ok, 0),
        Err(Error::Unsupported)
    );
    assert_eq!(
        resolve(Some(&[0, 2, 0, 1]), None, 1, b"disabled\0", 0),
        Err(Error::Unsupported)
    );
}

#[test]
fn rejects_self_routes_and_disabled_host_paths() {
    for (status, expected) in [
        (b"okay\0".as_slice(), Error::Conflict),
        (b"disabled\0", Error::Unsupported),
    ] {
        let mut fixture = Fixture::root();
        fixture.node(b"bridge");
        fixture.property(b"status", status);
        fixture.node(b"pci");
        fixture.property(b"device_type", b"pci\0");
        fixture.cells(b"phandle", &[1]);
        fixture.cells(b"#iommu-cells", &[1]);
        fixture.cells(b"iommu-map", &[0, 1, 0, 1]);
        fixture.end();
        fixture.end();
        let bytes = fixture.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        let host = tree.find_path(b"/bridge/pci").unwrap().unwrap();
        assert_eq!(host.pci_iommu_route(0), Err(expected));
    }
}

#[test]
fn singleton_rejects_mask_and_output_aliases() {
    for (map, mask, expected) in [
        (
            &[0x10, 1, 30, 2][..],
            Some(&[0xff][..]),
            Err(Error::Conflict),
        ),
        (
            &[0x10, 1, 30, 2, 0x20, 1, 31, 1],
            None,
            Err(Error::Conflict),
        ),
        (&[0x10, 1, 30, 2, 0x20, 2, 31, 1], None, Ok(Some(31))),
        (&[0x10, 1, 30, 1], None, Ok(None)),
    ] {
        let bytes = firmware(Some(map), mask, 1, b"okay\0");
        let tree = DeviceTree::new(&bytes).unwrap();
        let host = tree.find_path(b"/pci").unwrap().unwrap();
        assert_eq!(
            host.pci_singleton_iommu_route(0x11)
                .map(|r| r.map(|r| r.input)),
            expected
        );
    }
}

#[test]
fn singleton_checks_routes_in_other_enabled_hosts() {
    for (map, mask, status, expected) in [
        (
            Some([9, 1, 30, 2]),
            0xffff,
            b"okay\0".as_slice(),
            Err(Error::Conflict),
        ),
        (None, 0xffff, b"okay\0", Err(Error::Missing)),
        (None, 0xffff, b"disabled\0", Ok(Some(31))),
        (Some([8, 1, 30, 2]), 0xfffe, b"okay\0", Ok(Some(31))),
        (Some([8, 1, 31, 2]), 0xfffe, b"okay\0", Err(Error::Conflict)),
    ] {
        let mut f = Fixture::root();
        f.node(b"first");
        f.property(b"device_type", b"pci\0");
        f.cells(b"iommu-map", &[10, 1, 30, 2]);
        f.end();
        f.node(b"bus");
        f.property(b"status", status);
        f.node(b"second");
        f.property(b"device_type", b"pci\0");
        if let Some(map) = map {
            f.cells(b"iommu-map", &map);
            f.cells(b"iommu-map-mask", &[mask]);
        }
        f.end();
        f.end();
        f.node(b"iommu");
        f.cells(b"phandle", &[1]);
        f.cells(b"#iommu-cells", &[1]);
        f.end();
        let bytes = f.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        let first = tree.find_path(b"/first").unwrap().unwrap();
        assert_eq!(
            first
                .pci_singleton_iommu_route(11)
                .map(|r| r.map(|r| r.input)),
            expected
        );
    }
}

#[test]
fn ecam_addresses_are_relative_to_the_first_bus_and_within_the_aperture() {
    let resolve = |buses: &[u32], size, requester| {
        let mut f = Fixture::root();
        f.node(b"pci");
        f.property(b"device_type", b"pci\0");
        f.property(b"compatible", b"pci-host-ecam-generic\0");
        f.cells(b"bus-range", buses);
        f.cells(b"reg", &[0x8000_0000, size]);
        f.end();
        let bytes = f.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        tree.find_path(b"/pci")
            .unwrap()
            .unwrap()
            .pci_ecam_function(requester)
            .map(|range| (range.start().get(), range.length().get()))
    };
    assert_eq!(resolve(&[4, 5], 0x200000, 0x417), Ok((0x80017000, 4096)));
    assert_eq!(resolve(&[4, 5], 0x200000, 0x5ff), Ok((0x801ff000, 4096)));
    assert_eq!(resolve(&[4, 5], 0x1fffff, 0x5ff), Err(Error::Range));
    for buses in [&[4, 4][..], &[7, 3], &[4, 256]] {
        assert_eq!(resolve(buses, 0x200000, 0x500), Err(Error::Range));
    }
    assert_eq!(resolve(&[4], 0x200000, 0x400), Err(Error::Format));
}

#[test]
fn resolves_nonidentity_pci_memory_and_rejects_ambiguous_windows() {
    use limen_treaty::model::{ByteLength, ExternalAddress, PhysicalAddress};
    fn tree_bytes(windows: &[u32]) -> Vec<u8> {
        let mut f = Fixture::root();
        f.node(b"pci");
        f.property(b"device_type", b"pci\0");
        f.property(b"compatible", b"pci-host-ecam-generic\0");
        f.cells(b"#address-cells", &[3]);
        f.cells(b"#size-cells", &[2]);
        f.cells(b"ranges", windows);
        f.end();
        f.finish()
    }
    let mem = [0x0200_0000, 0, 0x1000, 0x9000, 0, 0x1000];
    let bytes = tree_bytes(&mem);
    let tree = DeviceTree::new(&bytes).unwrap();
    let host = tree.find_path(b"/pci").unwrap().unwrap();
    let window = host.pci_memory_window().unwrap();
    assert_eq!(window.host(), host.id());
    let bus = |base, len| {
        ExternalAddress::new(base)
            .range(ByteLength::new(len))
            .unwrap()
    };
    let physical = |base, len| {
        PhysicalAddress::new(base)
            .range(ByteLength::new(len))
            .unwrap()
    };
    assert_eq!(
        window.resolve(bus(0x1800, 0x800)),
        Ok(physical(0x9800, 0x800))
    );
    assert_eq!(
        window.locate(physical(0x9800, 0x800)),
        Ok(bus(0x1800, 0x800))
    );
    assert_eq!(window.resolve(bus(0x1800, 0x801)), Err(Error::Range));
    assert_eq!(window.locate(physical(0x1000, 4)), Err(Error::Range));
    for (sibling, err) in [
        (mem, Error::Conflict),
        ([0x0100_0000, 0, 0, 0x9800, 0, 4], Error::Conflict),
        ([0x4300_0000, 0, 0x1000, 0, 0, 4], Error::Conflict),
        ([0x0200_0000, 0, u32::MAX, 0, 0, 4], Error::Range),
        ([0x4200_1234, 0, 0, 0, 0, 4], Error::Unsupported),
    ] {
        let data = tree_bytes(&[mem, sibling].concat());
        let dt = DeviceTree::new(&data).unwrap();
        assert_eq!(
            dt.find_path(b"/pci")
                .unwrap()
                .unwrap()
                .pci_memory_window()
                .unwrap_err(),
            err
        );
    }
}
