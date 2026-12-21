//! Rootless RISC-V IOMMU whole-group protection on the fixed QEMU virt PCI bus.
use super::{boot_diagnostic, order, pci, ticks};
use core::{
    ptr::NonNull,
    sync::atomic::{AtomicBool, Ordering},
};
use guest::command::{CommandControl, Direction};
use metal::model::{ByteLength, ExternalAddress, ExternalRange, PhysicalAddress};
use {
    metal::{
        description::treaty::devicetree::{DeviceTree, Node},
        memory::access::treaty::{ram::MappedRange, register::RegisterWindow},
    },
    metal_riscv64::mmu::iommu::{
        DeviceOrder, Error,
        fixed::{Grant, Group, Member, Progress},
    },
};

#[path = "fixed_fault.rs"]
mod fixed_fault;
#[path = "fixed_topology.rs"]
mod topology;
static mut WORDS: [[u32; 3]; 2] = [[0xcccc_cccc; 3]; 2];
const PATTERNS: [u32; 2] = [0x5cd0_7a91, 0x90a5_cb63];
static HOLD: AtomicBool = AtomicBool::new(false);
struct Port {
    device: pci::edu::Edu,
    delayed: bool,
}
unsafe impl CommandControl for Port {
    fn supports(&self, start: u64, bytes: u64, direction: Direction) -> bool {
        self.device.supports(start, bytes, direction)
    }
    unsafe fn submit(&mut self, start: u64, bytes: u64, direction: Direction) -> bool {
        let accepted = unsafe { self.device.submit(start, bytes, direction) };
        // Deliver the real second write, then withhold its acknowledgement.
        accepted && !(self.delayed && direction == Direction::WriteMemory)
    }
}
unsafe impl metal::memory::access::treaty::Drain for Port {
    fn drained(&mut self) -> bool {
        self.device.drained() && !(self.delayed && HOLD.load(Ordering::Acquire))
    }
}

fn epoch(
    window: RegisterWindow<'static>,
    host: Node<'_, '_>,
    controller: Node<'_, '_>,
    endpoints: [pci::Edu; 2],
    words: [*mut u32; 2],
    direction: Direction,
) -> (RegisterWindow<'static>, [pci::Edu; 2]) {
    let inputs = endpoints.each_ref().map(pci::Edu::input);
    let ranges = words.map(|p| {
        ExternalAddress::new(p.addr() as u64)
            .range(ByteLength::new(4))
            .unwrap()
    });
    let mut iter = endpoints.into_iter().enumerate().map(|(i, mut endpoint)| {
        endpoint.source.stop().unwrap();
        let extent = PhysicalAddress::new(words[i].addr() as u64)
            .range(ByteLength::new(4))
            .unwrap();
        let ram = unsafe {
            MappedRange::from_identity(extent, NonNull::new(words[i].cast()).unwrap()).unwrap()
        };
        let grant = Grant {
            config: endpoint.source,
            driver: Port {
                device: endpoint.device,
                delayed: i == 1,
            },
            ram,
        };
        let rid = [pci::RID, super::SECOND_RID][i];
        unsafe {
            Member::admit(
                host, controller, rid, grant, ranges[i], direction, supported,
            )
        }
        .map_err(|(_, e)| e)
        .unwrap()
    });
    let members = [iter.next().unwrap(), iter.next().unwrap()];
    let mut group = unsafe { Group::admit(window, DeviceOrder::native(), members) }
        .map_err(|(_, _, e)| e)
        .unwrap();
    group.shut().unwrap();
    let (window, members) = group
        .release()
        .ok()
        .expect("unopened configuration returned");
    let group = unsafe { Group::admit(window, DeviceOrder::native(), members) }
        .map_err(|(_, _, e)| e)
        .unwrap();
    // One hart, one test invocation, no IRQ user. The original authority stays
    // in a resident slot when the business entry returns after both submissions.
    assert!(unsafe { (*(&raw mut OWNER)).replace(group) }.is_none());
    let confirmed = start(inputs, ranges, direction);
    let (window, members) = finish(inputs, ranges, direction);
    assert_eq!(confirmed, direction == Direction::ReadMemory);
    let mut i = 0;
    let endpoints = members.map(|member| {
        let Grant {
            mut config,
            driver,
            ram,
        } = member.release();
        assert!(!config.enabled().unwrap());
        assert_eq!(ram.physical().start().get(), words[i].addr() as u64);
        let result = pci::Edu {
            source: config,
            device: driver.device,
            input: inputs[i],
        };
        i += 1;
        result
    });
    (window, endpoints)
}

type Original = Group<'static, Port, 2>;
static mut OWNER: Option<Original> = None;

fn supported(port: &Port, range: ExternalRange, direction: Direction) -> bool {
    port.supports(range.start().get(), range.length().get(), direction)
}

fn submit(
    group: &mut Original,
    input: u32,
    range: ExternalRange,
    direction: Direction,
) -> Result<(), Error> {
    let accepted = unsafe {
        group.with_access(
            input,
            range,
            direction,
            supported,
            |port, range, direction| {
                port.submit(range.start().get(), range.length().get(), direction)
            },
        )
    }?;
    accepted.then_some(()).ok_or(Error::Unconfirmed)
}

fn start(inputs: [u32; 2], ranges: [ExternalRange; 2], direction: Direction) -> bool {
    let mut confirmed = false;
    let group = unsafe { (*(&raw mut OWNER)).as_mut() }.unwrap();
    group.open().unwrap();
    assert_eq!(super::retry(|| group.advance()), Progress::Open);
    assert_eq!(
        submit(group, inputs[0], ranges[1], direction),
        Err(Error::Address)
    );
    assert_eq!(
        submit(group, inputs[1] + 1, ranges[1], direction),
        Err(Error::Address)
    );
    let other_direction = match direction {
        Direction::ReadMemory => Direction::WriteMemory,
        Direction::WriteMemory => Direction::ReadMemory,
    };
    assert_eq!(
        submit(group, inputs[0], ranges[0], other_direction),
        Err(Error::Address)
    );
    let too_small: ExternalRange = ranges[0].start().range(ByteLength::new(1)).unwrap();
    assert_eq!(
        submit(group, inputs[0], too_small, direction),
        Err(Error::Address)
    );
    for i in 0..2 {
        let result = submit(group, inputs[i], ranges[i], direction);
        if i == 1 {
            confirmed = result.is_ok();
        }
        if i == 1 && direction == Direction::WriteMemory {
            assert_eq!(result, Err(Error::Unconfirmed));
        } else {
            result.unwrap();
        }
        assert_eq!(
            submit(group, inputs[i], ranges[i], direction),
            Err(Error::Busy)
        );
    }
    confirmed
}

fn finish(
    inputs: [u32; 2],
    ranges: [ExternalRange; 2],
    direction: Direction,
) -> (RegisterWindow<'static>, [Member<Port>; 2]) {
    let original = unsafe { &mut *(&raw mut OWNER) };
    let group = original.as_mut().unwrap();
    HOLD.store(true, Ordering::Release);
    group.shut().unwrap();
    assert_eq!(
        submit(group, inputs[1], ranges[1], direction),
        Err(Error::Mode)
    );
    let deadline = ticks() + 20_000_000;
    while !group.drained(inputs[0]).unwrap() {
        assert!(ticks() < deadline);
        assert_eq!(group.advance().unwrap(), Progress::Draining);
    }
    assert_eq!(group.advance().unwrap(), Progress::Draining);
    assert!(!group.drained(inputs[1]).unwrap());
    let group = original
        .take()
        .unwrap()
        .release()
        .err()
        .expect("peer still holds all originals");
    let group = original.insert(group);
    HOLD.store(false, Ordering::Release);
    while super::retry(|| group.advance()) != Progress::Returned {
        assert!(ticks() < deadline);
    }
    assert!(group.drained(inputs[1]).unwrap());
    assert_eq!(group.open(), Err(Error::Mode));
    original.take().unwrap().release().ok().unwrap()
}

pub(super) fn check_topology(tree: &DeviceTree<'_>) {
    let mut hosts = tree.nodes().filter(|node| {
        node.compatible(b"pci-host-ecam-generic").unwrap() && node.enabled().unwrap()
    });
    let host = hosts.next().unwrap();
    assert!(hosts.next().is_none());
    topology::check(host);
}

pub(super) fn check(
    tree: &DeviceTree<'_>,
    mut window: RegisterWindow<'static>,
    endpoints: [pci::Edu; 2],
) -> (RegisterWindow<'static>, [pci::Edu; 2]) {
    let host = tree
        .nodes()
        .find(|node| node.compatible(b"pci-host-ecam-generic").unwrap() && node.enabled().unwrap())
        .unwrap();
    let controller = tree
        .node(
            host.pci_singleton_iommu_route(pci::RID)
                .unwrap()
                .unwrap()
                .controller,
        )
        .unwrap();
    let words = unsafe { [&raw mut WORDS[0][1], &raw mut WORDS[1][1]] };
    let original = unsafe { window.read_u64(0x10) }.unwrap();
    assert_eq!(original & 0x1f, 0);
    for (word, pattern) in words.into_iter().zip(PATTERNS) {
        unsafe { word.write_volatile(pattern) };
    }
    order();
    let (window, endpoints) = epoch(
        window,
        host,
        controller,
        endpoints,
        words,
        Direction::ReadMemory,
    );
    for (word, pattern) in words.into_iter().zip(PATTERNS) {
        unsafe { word.write_volatile(!pattern) };
    }
    order();
    let (mut window, mut endpoints) = epoch(
        window,
        host,
        controller,
        endpoints,
        words,
        Direction::WriteMemory,
    );
    for (word, pattern) in words.into_iter().zip(PATTERNS) {
        assert_eq!(unsafe { word.read_volatile() }, pattern);
        assert_eq!(unsafe { word.sub(1).read_volatile() }, 0xcccc_cccc);
        assert_eq!(unsafe { word.add(1).read_volatile() }, 0xcccc_cccc);
    }
    assert_eq!(unsafe { window.read_u64(0x10) }.unwrap(), original);
    fixed_fault::check(&mut window, &mut endpoints, words);
    boot_diagnostic::write(
        "\nPASS fixed-pci-protection members=2 bare=2 off-fault-records=2 drained=2 original=1 successor=1 uncertain=1\n",
    );
    (window, endpoints)
}
