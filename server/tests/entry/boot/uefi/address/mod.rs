//! Actual PE entry to fixed-address native witness on the major processor.
//! The separately reserved witness is position-independent within its code
//! page. It does not rebase the loaded PE or retain any reference into it.
use core::{
    fmt::Write,
    ops::Range,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
use guest::Boot;
use metal::model::{InternalAddress, PhysicalAddress};
use metal::{
    boot::treaty,
    memory::mmu::treaty::{LeafAccess, Memory, Privilege},
};
#[cfg(target_arch = "aarch64")]
use metal_aarch64::mmu::format::Descriptors;
#[cfg(target_arch = "x86_64")]
use metal_x86_64::mmu::format::Descriptors;
use uefi::{
    Status,
    boot::{AllocateType, MemoryType},
};

#[cfg(target_arch = "x86_64")]
#[path = "x86.rs"]
pub(crate) mod native;
#[cfg(target_arch = "aarch64")]
#[path = "arm.rs"]
pub(crate) mod native;
mod nest;

const PAGE: usize = 4096;
const READ: usize = native::HIGH + PAGE;
const GUARD: usize = native::HIGH + 2 * PAGE;
const STACK: usize = native::HIGH + 3 * PAGE;
const TOP: usize = STACK + PAGE;
const DESCRIPTION: usize = native::HIGH + 8 * PAGE;
const ROOT_ONLY: usize = native::HIGH + 9 * PAGE;
const MARK: usize = 0x800;
const VALUE: u64 = 0x4c696d656e;
const BOOT_PAGES: usize = 32;
#[cfg(target_arch = "x86_64")]
const PAGES: usize = BOOT_PAGES
    + if crate::ROOT_ROUND_TRIP {
        nest::round_trip::PAGES
    } else {
        0
    };
#[cfg(target_arch = "aarch64")]
const PAGES: usize = BOOT_PAGES
    + if crate::LOWER_HANDOFF && !crate::PRIVATE_STACK_HANDOFF {
        nest::lower::round_trip::PAGES
    } else {
        0
    };
const ADDRESS: u64 = 0x000f_ffff_ffff_f000;
static SUPPLY: AtomicUsize = AtomicUsize::new(0);

pub fn reserve() -> Result<(), Status> {
    let pages = uefi::boot::allocate_pages(AllocateType::AnyPages, MemoryType::LOADER_DATA, PAGES)
        .map_err(|error| error.status())?;
    assert_eq!(
        SUPPLY.swap(pages.as_ptr().expose_provenance(), Ordering::Relaxed),
        0
    );
    nest::reserve()
}

pub(crate) struct Tables {
    pub(crate) base: usize,
    pub(crate) used: usize,
}

impl Tables {
    fn new(base: usize) -> Self {
        // Three separate physical pages are reserved for the stable image.
        Self { base, used: 3 }
    }

    fn table(&mut self) -> usize {
        assert!(self.used < BOOT_PAGES, "bounded initial translation supply");
        let page = self.base + self.used * PAGE;
        self.used += 1;
        page
    }

    fn map(
        &mut self,
        format: native::Format,
        root: usize,
        depth: usize,
        va: usize,
        pa: usize,
        access: LeafAccess,
    ) {
        self.map_with(format, root, depth, va, pa, access, Memory::Normal);
    }

    fn map_with(
        &mut self,
        format: native::Format,
        root: usize,
        depth: usize,
        va: usize,
        pa: usize,
        access: LeafAccess,
        memory: Memory,
    ) {
        self.map_with_rights(
            format,
            root,
            depth,
            va,
            pa,
            access,
            memory,
            Privilege::Kernel,
        );
    }

    pub(crate) fn map_with_rights(
        &mut self,
        format: native::Format,
        root: usize,
        depth: usize,
        va: usize,
        pa: usize,
        access: LeafAccess,
        memory: Memory,
        privilege: Privilege,
    ) {
        let address = InternalAddress::new(va as u64);
        let mut table = root;
        for level in (1..depth).rev() {
            let index = format.index(address, level).unwrap();
            let entry = unsafe { &mut *ptr::with_exposed_provenance_mut::<u64>(table + 8 * index) };
            if *entry == 0 {
                let child = PhysicalAddress::new(self.table() as u64);
                *entry = native::branch(format, child).unwrap();
            }
            table = (*entry & ADDRESS) as usize;
        }
        let index = format.index(address, 0).unwrap();
        let entry = unsafe { &mut *ptr::with_exposed_provenance_mut::<u64>(table + 8 * index) };
        let expected = format
            .leaf(
                PhysicalAddress::new(pa as u64),
                0,
                privilege,
                access,
                memory,
            )
            .unwrap();
        assert!(
            *entry == 0 || *entry == expected,
            "conflicting PE permissions"
        );
        *entry = expected;
    }
}

fn align_up(value: usize) -> usize {
    value.checked_add(PAGE - 1).unwrap() & !(PAGE - 1)
}

pub(crate) struct Image<'a> {
    pub(crate) guards: Option<[usize; 2]>,
    pub(crate) start: usize,
    pub(crate) bytes: &'a [u8],
}

impl Image<'_> {
    fn word(&self, at: usize) -> usize {
        u16::from_le_bytes(self.bytes[at..at + 2].try_into().unwrap()) as usize
    }

    fn dword(&self, at: usize) -> usize {
        u32::from_le_bytes(self.bytes[at..at + 4].try_into().unwrap()) as usize
    }

    fn contains(&self, at: usize) -> bool {
        (self.start..self.start + self.bytes.len()).contains(&at)
    }

    fn retain(&self, tables: &mut Tables, format: native::Format, root: usize, depth: usize) {
        assert_eq!(&self.bytes[..2], b"MZ");
        let pe = self.dword(0x3c);
        assert_eq!(&self.bytes[pe..pe + 4], b"PE\0\0");
        let sections = self.word(pe + 6);
        let header = pe + 24;
        assert_eq!(self.word(header), 0x20b);
        assert_eq!(self.dword(header + 32), PAGE);
        let entry = self.dword(header + 16);
        let headers_end = align_up(self.dword(header + 60));
        assert!(entry < self.bytes.len() && headers_end <= self.bytes.len());
        for offset in (0..headers_end).step_by(PAGE) {
            let at = self.start + offset;
            tables.map(format, root, depth, at, at, LeafAccess::ReadOnly);
        }
        let first = header + self.word(pe + 20);
        let mut contains_entry = false;
        for index in 0..sections {
            let section = first + index * 40;
            let start = self.dword(section + 12);
            let length = self.dword(section + 8).max(self.dword(section + 16));
            let flags = self.dword(section + 36);
            let execute = flags & 0x2000_0000 != 0;
            let write = flags & 0x8000_0000 != 0;
            let read = flags & 0x4000_0000 != 0;
            if length == 0 || !read && !execute && !write {
                continue;
            }
            let end = align_up(start.checked_add(length).unwrap());
            assert!(headers_end <= start && end <= self.bytes.len());
            assert!(start.is_multiple_of(PAGE));
            let access = match (execute, write) {
                (true, false) => LeafAccess::ReadExecute,
                (false, true) => LeafAccess::ReadWrite,
                (false, false) => LeafAccess::ReadOnly,
                (true, true) => panic!("writable PE code"),
            };
            contains_entry |= execute && (start..end).contains(&entry);
            for offset in (start..end).step_by(PAGE) {
                let at = self.start + offset;
                if self.guards.is_some_and(|guards| guards.contains(&at)) {
                    assert_eq!(access, LeafAccess::ReadWrite);
                    continue;
                }
                tables.map(format, root, depth, at, at, access);
            }
        }
        assert!(contains_entry, "firmware entry covered by PE text");
    }
}

fn disjoint(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.end <= b.start || b.end <= a.start
}

#[derive(Clone, Copy)]
struct HandoffImage {
    base: usize,
    descriptor_page: usize,
    description: usize,
    expected: u64,
}

impl HandoffImage {
    fn pages(self) -> [(usize, usize, LeafAccess); 4] {
        [
            (native::HIGH, self.base, LeafAccess::ReadExecute),
            (READ, self.base + PAGE, LeafAccess::ReadOnly),
            (STACK, self.base + 2 * PAGE, LeafAccess::ReadWrite),
            (DESCRIPTION, self.descriptor_page, LeafAccess::ReadOnly),
        ]
    }
}

#[allow(dead_code)] // The two-PE guest uses the distinct startup path.
pub fn check(boot: Boot<'_>) -> ! {
    check_image(boot, Scenario::Local)
}

#[cfg(target_arch = "aarch64")]
#[allow(dead_code)] // Only the two-PE guest selects this entry.
pub fn check_peer(boot: Boot<'_>) -> ! {
    check_image(boot, Scenario::Peer)
}

#[cfg(target_arch = "aarch64")]
#[allow(dead_code)] // Only the cross-root Unit guest selects this entry.
pub fn check_peer_unit(boot: Boot<'_>) -> ! {
    check_image(boot, Scenario::Unit)
}

#[derive(Clone, Copy)]
enum Scenario {
    Local,
    #[cfg(target_arch = "aarch64")]
    Peer,
    #[cfg(target_arch = "aarch64")]
    Unit,
}

fn check_image(mut boot: Boot<'_>, scenario: Scenario) -> ! {
    #[cfg(target_arch = "aarch64")]
    let startup = (!matches!(scenario, Scenario::Local)).then(|| {
        let map = uefi_fixture::check_handoff(&boot, None);
        uefi_fixture::inspect(&boot, &map)
    });
    #[cfg(target_arch = "x86_64")]
    let Scenario::Local = scenario;
    let map = boot.firmware_map().expect("final UEFI map");
    let base = SUPPLY.load(Ordering::Relaxed);
    assert!(base != 0 && base.is_multiple_of(PAGE));
    let reserved = base..base.checked_add(PAGES * PAGE).unwrap();
    let loaded = boot.image();
    let low = loaded.start().get() as usize..loaded.end().get() as usize;
    assert!(low.start.is_multiple_of(PAGE) && low.end.is_multiple_of(PAGE));
    assert!(disjoint(&reserved, &low));
    assert!(map.regions().any(|r| r.kind == 2
        && r.physical.start().get() as usize <= reserved.start
        && reserved.end <= r.physical.end().get() as usize));

    // Observe a real field from the final firmware description, then retain
    // its source page read-only. No fixture datum substitutes for the map.
    let descriptors = map.descriptors().as_ptr_range();
    let (ordinal, region) = map
        .regions()
        .enumerate()
        .find(|(_, region)| region.kind == 7 && region.physical.start().get() != 0)
        .expect("actual ConventionalMemory descriptor");
    let field = descriptors.start.addr() + ordinal * map.stride() + 8;
    let descriptor_page = field & !(PAGE - 1);
    assert!(field.is_multiple_of(8) && field + 8 <= descriptors.end.addr());
    assert!(field + 8 <= descriptor_page + PAGE);
    let source = descriptor_page..descriptor_page + PAGE;
    assert!(disjoint(&source, &reserved) && disjoint(&source, &low));
    let expected = unsafe { ptr::with_exposed_provenance::<u64>(field).read_volatile() };
    assert_eq!(expected, region.physical.start().get());

    let image = Image {
        guards: None,
        start: low.start,
        bytes: unsafe {
            core::slice::from_raw_parts(ptr::with_exposed_provenance(low.start), low.len())
        },
    };
    let stack = boot.stack_range();
    assert!(image.contains(stack.start) && image.contains(stack.end - 1));

    unsafe { ptr::with_exposed_provenance_mut::<u8>(base).write_bytes(0, reserved.len()) };
    let window = nest::inspect(&boot);
    let mut tables = Tables::new(base);
    let machine = native::Machine::current(boot.processor(), &image);
    let (lower, upper) = machine.roots(&mut tables, &image);
    machine.retain_window(&mut tables, lower, window);
    let high = machine.high();
    let code = native::code();
    assert!(!code.is_empty() && code.len() <= PAGE);
    unsafe {
        ptr::copy_nonoverlapping(
            code.as_ptr(),
            ptr::with_exposed_provenance_mut(base),
            code.len(),
        )
    };
    #[cfg(target_arch = "aarch64")]
    if crate::LOWER_HANDOFF {
        native::place_lower_switch(base);
    }
    #[cfg(target_arch = "aarch64")]
    if crate::LOWER_HANDOFF && !crate::PRIVATE_STACK_HANDOFF {
        unsafe { nest::lower::round_trip::initialize_marker(base + BOOT_PAGES * PAGE) };
    }
    machine.prepare_read(base + PAGE);
    unsafe { ptr::with_exposed_provenance_mut::<u64>(base + PAGE + MARK).write(VALUE) };
    #[cfg(target_arch = "x86_64")]
    if crate::ROOT_ROUND_TRIP {
        nest::round_trip::prepare_witness(base + BOOT_PAGES * PAGE);
    }
    let description = DESCRIPTION + field % PAGE;
    let image = HandoffImage {
        base,
        descriptor_page,
        description,
        expected,
    };
    for (va, pa, access) in image.pages() {
        tables.map(high, upper, 4, va, pa, access);
    }
    let mut plan = nest::prepare(&mut boot, window, high, image, lower, upper);
    #[cfg(target_arch = "aarch64")]
    {
        plan.startup = startup.map(|startup| match scenario {
            Scenario::Local => unreachable!(),
            Scenario::Peer => nest::PeerStartup::Native(startup),
            Scenario::Unit => nest::PeerStartup::Unit(nest::UnitStartup {
                startup,
                major: boot.take_major().expect("original UEFI Major"),
                terminal: boot.terminal(),
            }),
        });
    }
    // Only integers representing the new mapping and original physical
    // extents cross the transition; no borrow of the low Boot is live.
    if let Some(mut console) = treaty::console() {
        let _ = writeln!(
            console,
            "M1 UEFI image={:#x}..{:#x} run-pa={:#x} run-va={:#x}..{:#x} guard={:#x} roots={:#x}/{:#x} description-pa={:#x} description-va={:#x} value={:#x}",
            low.start,
            low.end,
            base,
            native::HIGH,
            TOP,
            GUARD,
            lower,
            upper,
            field,
            description,
            expected
        );
    }
    unsafe { machine.enter(lower, upper, image, &mut plan) }
}
