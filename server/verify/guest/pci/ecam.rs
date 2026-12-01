//! An EDU function on the virt PCI host with a firmware-routed controller input.
use limen_server::metal::{
    memory::access::treaty::device::DeviceWindow,
    platform::{description::treaty::devicetree::DeviceTree, pci::EcamBusMaster},
};
use limen_treaty::model::{ByteLength, InternalAddress, PhysicalAddress, PhysicalRange};

#[path = "edu.rs"]
mod edu;
use edu::Direction;

pub const RID: u16 = 6 << 3;
#[path = "aperture.rs"]
mod aperture;

pub struct Edu {
    device: edu::Edu,
    pub source: EcamBusMaster<'static>,
    input: u32,
}

impl Edu {
    pub fn open(
        tree: &DeviceTree<'_>,
        expected: PhysicalRange,
        requester: u16,
        aperture_slot: Option<u8>,
        order: fn(),
        now: fn() -> u64,
        hertz: u64,
    ) -> Self {
        let mut hosts = tree.nodes().filter(|node| {
            node.compatible(b"pci-host-ecam-generic").unwrap() && node.enabled().unwrap()
        });
        let host = hosts.next().unwrap();
        assert!(hosts.next().is_none());
        let route = host.pci_singleton_iommu_route(requester).unwrap().unwrap();
        let controller = tree.node(route.controller).unwrap();
        assert_eq!(controller.register(0).unwrap(), expected);
        let function = host.pci_ecam_function(requester).unwrap();
        let mut cfg = unsafe {
            DeviceWindow::admit(function, InternalAddress::new(function.start().get())).unwrap()
        };
        let bar = aperture::prepare(
            &mut cfg,
            host.property(b"ranges").unwrap().unwrap(),
            aperture_slot,
            order,
        );
        let original = cfg.physical();
        let mut source = unsafe { EcamBusMaster::admit(cfg, order) }
            .map_err(|(_, error)| error)
            .unwrap();
        assert_eq!(source.physical(), original);
        unsafe { source.enable() }.unwrap();
        let extent = PhysicalAddress::new(bar)
            .range(ByteLength::new(1 << 20))
            .unwrap();
        let bar = unsafe { DeviceWindow::admit(extent, InternalAddress::new(bar)).unwrap() };
        Self {
            device: edu::Edu::admit(bar, order, now, hertz, u32::MAX),
            input: route.input,
            source,
        }
    }

    pub fn input(&self) -> u32 {
        self.input
    }

    pub fn transfer(&mut self, iova: u32, write: bool) {
        let direction = if write {
            Direction::ToRam
        } else {
            Direction::FromRam
        };
        // Each caller owns the one selected endpoint and its RAM fixture.
        unsafe { self.device.transfer(iova, direction) };
    }
}
