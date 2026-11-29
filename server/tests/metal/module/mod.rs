mod lifecycle;

use limen_server::metal::memory::access::treaty::ram::MappedRange;
use limen_server::metal::memory::mmu::{
    internal::riscv64::{encoder, format::Format},
    treaty::GEOMETRY,
};
use limen_server::metal::module::treaty::{
    Contract, Error, Machine, ModuleImage, SegmentPermissions,
};
use limen_treaty::model::{ByteLength, InternalAddress, PageSize, PhysicalAddress, PhysicalRange};
use std::mem::MaybeUninit;

const PAGE: PageSize = PageSize::new(4096).unwrap();
const VIRTUAL: u64 = 0x4000_0000;
const PHYSICAL: PhysicalAddress = PhysicalAddress::new(0x20_0000);
const IMAGES: [(Machine, &[u8]); 3] = [
    (
        Machine::Riscv64,
        include_bytes!(concat!(env!("OUT_DIR"), "/riscv64.elf")),
    ),
    (
        Machine::X86_64,
        include_bytes!(concat!(env!("OUT_DIR"), "/x86_64.elf")),
    ),
    (
        Machine::Aarch64,
        include_bytes!(concat!(env!("OUT_DIR"), "/aarch64.elf")),
    ),
];
const ROOTS: [(Format, &[u8]); 3] = [
    (
        Format::Sv39,
        include_bytes!(concat!(env!("OUT_DIR"), "/sv39-root.elf")),
    ),
    (
        Format::Sv48,
        include_bytes!(concat!(env!("OUT_DIR"), "/sv48-root.elf")),
    ),
    (
        Format::Sv57,
        include_bytes!(concat!(env!("OUT_DIR"), "/sv57-root.elf")),
    ),
];
const SV39_ROOT: &[u8] = ROOTS[0].1;
const ROOT: Contract<'static> = encoder::contract(Format::Sv39);

#[derive(Clone, Copy)]
struct Program {
    header: usize,
    kind: u32,
    offset: usize,
    address: usize,
    file_size: usize,
    memory_size: usize,
}

fn word(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn programs(bytes: &[u8]) -> impl Iterator<Item = Program> + '_ {
    let start = word(bytes, 32) as usize;
    let length = usize::from(u16::from_le_bytes([bytes[54], bytes[55]]));
    let count = usize::from(u16::from_le_bytes([bytes[56], bytes[57]]));
    (0..count).map(move |index| {
        let header = start + index * length;
        Program {
            header,
            kind: u32::from_le_bytes(bytes[header..header + 4].try_into().unwrap()),
            offset: word(bytes, header + 8) as usize,
            address: word(bytes, header + 16) as usize,
            file_size: word(bytes, header + 32) as usize,
            memory_size: word(bytes, header + 40) as usize,
        }
    })
}

fn program(bytes: &[u8], kind: u32) -> Program {
    programs(bytes)
        .find(|program| program.kind == kind)
        .unwrap()
}

fn note_property(bytes: &[u8], path: &[u8], name: &[u8]) -> usize {
    let note = program(bytes, 4);
    let name_length =
        u32::from_le_bytes(bytes[note.offset..note.offset + 4].try_into().unwrap()) as usize;
    let fdt_length =
        u32::from_le_bytes(bytes[note.offset + 4..note.offset + 8].try_into().unwrap()) as usize;
    let fdt_start = note.offset + 12 + name_length.next_multiple_of(4);
    let description =
        limen_server::metal::platform::description::treaty::devicetree::DeviceTree::new(
            &bytes[fdt_start..fdt_start + fdt_length],
        )
        .unwrap();
    let property = description
        .find_path(path)
        .unwrap()
        .unwrap()
        .property(name)
        .unwrap()
        .unwrap();
    property.as_ptr().addr() - bytes.as_ptr().addr()
}

fn relative_entry(bytes: &[u8]) -> usize {
    let dynamic = program(bytes, 2);
    let virtual_address = bytes[dynamic.offset..dynamic.offset + dynamic.file_size]
        .as_chunks::<16>()
        .0
        .iter()
        .find(|record| word(*record, 0) == 7)
        .map(|record| word(record, 8) as usize)
        .unwrap();
    let load = programs(bytes)
        .find(|program| {
            program.kind == 1
                && (program.address..program.address + program.file_size).contains(&virtual_address)
        })
        .unwrap();
    load.offset + (virtual_address - load.address)
}

fn strip_sections(bytes: &[u8]) -> Vec<u8> {
    let end = programs(bytes)
        .map(|program| program.offset + program.file_size)
        .max()
        .unwrap();
    let mut bytes = bytes[..end].to_vec();
    bytes[40..48].fill(0);
    bytes[58..64].fill(0);
    bytes
}

fn mapped(bytes: &mut [MaybeUninit<u8>]) -> MappedRange<'_> {
    let extent = PHYSICAL.range(ByteLength::new(bytes.len() as u64)).unwrap();
    // This test fixture owns the simulation buffer exclusively. Its byte
    // order models the supplied physical range, independent of its Host address.
    unsafe { MappedRange::new(extent, bytes).unwrap() }
}

#[test]
fn prepares_independently_linked_programs_using_only_program_headers() {
    for (machine, bytes) in IMAGES {
        let bytes = strip_sections(bytes);
        let image = ModuleImage::read(&bytes, machine, PAGE).unwrap();
        let description = image.description();
        assert_eq!(description.abi(), 1);
        let interface = description.interface(GEOMETRY).unwrap();
        assert_eq!(interface.contract(), GEOMETRY);
        assert_eq!(interface.version(), 1);
        assert_eq!(interface.entry().get(), word(&bytes, 24));

        let length = image.required_length().as_usize().unwrap();
        let mut buffer = vec![MaybeUninit::new(0xa5); length];
        let mut storage = mapped(&mut buffer);
        let plan = image
            .prepare(&mut storage, InternalAddress::new(VIRTUAL))
            .unwrap();
        assert_eq!(plan.physical(), storage.physical());
        assert_eq!(
            plan.internal(),
            InternalAddress::new(VIRTUAL)
                .range(ByteLength::new(length as u64))
                .unwrap()
        );
        assert_eq!(
            plan.entry(GEOMETRY),
            Some(InternalAddress::new(VIRTUAL + interface.entry().get()))
        );

        let permissions = [
            SegmentPermissions::ReadOnly,
            SegmentPermissions::ReadExecute,
            SegmentPermissions::ReadWrite,
        ];
        let segments = plan.segments().collect::<Vec<_>>();
        assert_eq!(segments.len(), permissions.len());
        for (index, (segment, expected)) in segments.iter().zip(permissions).enumerate() {
            assert_eq!(segment.permissions, expected);
            let offset = index as u64 * PAGE.get();
            let physical = PhysicalRange::new(
                PhysicalAddress::new(PHYSICAL.get() + offset),
                PhysicalAddress::new(PHYSICAL.get() + offset + PAGE.get()),
            )
            .unwrap();
            assert_eq!(segment.physical, physical);
            assert_eq!(
                segment.internal,
                InternalAddress::new(VIRTUAL + offset)
                    .range(ByteLength::new(PAGE.get()))
                    .unwrap()
            );
        }

        let bytes_after = storage
            .bytes()
            .iter()
            // The fixture pre-initializes each byte, and prepare writes bytes only.
            .map(|byte| unsafe { byte.assume_init() })
            .collect::<Vec<_>>();
        let relocation = relative_entry(&bytes);
        let site = word(&bytes, relocation) as usize;
        let target = word(&bytes, relocation + 16);
        assert_eq!(word(&bytes_after, site), VIRTUAL + target);
        assert_eq!(word(&bytes_after, target as usize), PAGE.get());

        let code = programs(&bytes)
            .find(|program| {
                program.kind == 1 && program.address == interface.entry().get() as usize
            })
            .unwrap();
        assert_eq!(
            bytes_after[code.address..code.address + code.file_size],
            bytes[code.offset..code.offset + code.file_size],
        );
        let data = programs(&bytes)
            .find(|program| {
                program.kind == 1
                    && program.address <= site
                    && site < program.address + program.file_size
            })
            .unwrap();
        assert!(data.memory_size > data.file_size);
        assert!(
            bytes_after[data.address + data.file_size..data.address + data.memory_size]
                .iter()
                .all(|byte| *byte == 0)
        );
    }
}

#[test]
fn rejects_malformed_permissions_note_and_relative_record() {
    let (machine, original) = IMAGES[1];
    let note = program(original, 4);
    let load = program(original, 1);
    let relocation = relative_entry(original);

    let entry_offset = note_property(original, b"/interfaces/mmu-geometry", b"entry");

    // The independently linked fixtures contain a single RELATIVE record.
    let cases: [(usize, &[u8]); 9] = [
        (load.header + 4, &7_u32.to_le_bytes()),
        (load.header + 40, &0_u64.to_le_bytes()),
        (load.header + 40, &(PAGE.get() + 8).to_le_bytes()),
        (note.offset + 8, &2_u32.to_le_bytes()),
        (entry_offset, &0x2000_u64.to_be_bytes()),
        (relocation, &u64::MAX.to_le_bytes()),
        (relocation + 8, &0_u32.to_le_bytes()),
        (relocation + 12, &1_u32.to_le_bytes()),
        (relocation + 16, &u64::MAX.to_le_bytes()),
    ];
    for (offset, replacement) in cases {
        let mut broken = original.to_vec();
        broken[offset..offset + replacement.len()].copy_from_slice(replacement);
        assert!(
            ModuleImage::read(&broken, machine, PAGE).is_err(),
            "corruption at {offset:#x}"
        );
    }
    assert!(ModuleImage::read(original, Machine::Aarch64, PAGE).is_err());
    assert!(ModuleImage::read(&original[..64], machine, PAGE).is_err());
}

#[test]
fn riscv64_entry_needs_the_file_bytes_for_its_instruction_width() {
    let (machine, source) = IMAGES[0];
    let mut bytes = source.to_vec();
    let text = programs(source)
        .find(|program| program.kind == 1 && program.address == word(source, 24) as usize)
        .unwrap();
    bytes[48] |= 1;
    bytes[text.header + 32..text.header + 40].copy_from_slice(&2u64.to_le_bytes());
    bytes[text.offset..text.offset + 2].copy_from_slice(&[0x01, 0]);
    assert!(ModuleImage::read(&bytes, machine, PAGE).is_ok());

    bytes[text.offset] = 0x13;
    assert!(matches!(
        ModuleImage::read(&bytes, machine, PAGE),
        Err(Error::Range)
    ));
}

#[test]
fn selects_a_unique_provider_from_the_original_images() {
    let (machine, bytes) = IMAGES[1];
    let select = |source: &[&'static [u8]]| ModuleImage::select(source, machine, PAGE, GEOMETRY);
    assert!(select(&[]).unwrap().is_none());
    let source = [bytes];
    let selected = select(&source).unwrap().unwrap();
    assert_eq!(selected.description().interfaces().len(), 1);
    assert!(matches!(select(&[bytes; 2]), Err(Error::Conflict)));
    assert!(matches!(select(&[bytes; 17]), Err(Error::Capacity)));
    assert!(select(&[bytes, &bytes[..64]]).is_err());
}

#[test]
fn selects_distinct_riscv64_geometry_and_root_images() {
    let (machine, geometry) = IMAGES[0];
    let sources = [geometry, ROOTS[0].1, ROOTS[1].1, ROOTS[2].1];
    let contracts = [
        GEOMETRY,
        ROOT,
        encoder::contract(Format::Sv48),
        encoder::contract(Format::Sv57),
    ];
    for (bytes, own) in sources.into_iter().zip(contracts) {
        let selected = ModuleImage::select(&sources, machine, PAGE, own)
            .unwrap()
            .unwrap();
        let description = selected.description();
        assert_eq!(description.abi(), if own == GEOMETRY { 1 } else { 2 });
        assert_eq!(description.interfaces().len(), 1);
        for other in contracts.into_iter().filter(|&contract| contract != own) {
            assert!(description.interface(other).is_none());
        }
        let offered = description.interface(own).unwrap();
        assert_eq!(offered.contract(), own);
        assert_eq!(offered.entry().get(), word(bytes, 24));
        assert_eq!(offered.version(), 1);
        let mut duplicate = sources.to_vec();
        duplicate.push(bytes);
        assert!(matches!(
            ModuleImage::select(&duplicate, machine, PAGE, own),
            Err(Error::Conflict)
        ));
    }
}

#[test]
fn selects_only_the_exact_abi_and_contract_version() {
    for (machine, bytes, name, path, property, replacement, offered) in [
        (
            Machine::Riscv64,
            SV39_ROOT,
            ROOT,
            b"/".as_slice(),
            b"abi".as_slice(),
            7_u32,
            Contract::new(b"shuyra,sv39-root", 7, 1),
        ),
        (
            Machine::Riscv64,
            SV39_ROOT,
            ROOT,
            b"/interfaces/sv39-root",
            b"version",
            2,
            Contract::new(b"shuyra,sv39-root", 2, 2),
        ),
        (
            Machine::X86_64,
            IMAGES[1].1,
            GEOMETRY,
            b"/",
            b"abi",
            2,
            Contract::new(b"shuyra,mmu-geometry", 2, 1),
        ),
    ] {
        let offset = note_property(bytes, path, property);
        let mut modified = bytes.to_vec();
        modified[offset..offset + 4].copy_from_slice(&replacement.to_be_bytes());
        let image = ModuleImage::read(&modified, machine, PAGE).unwrap();
        assert!(image.description().interface(offered).is_some());
        assert!(
            ModuleImage::select(&[&modified], machine, PAGE, name)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn reads_a_contract_name_owned_by_another_domain() {
    let machine = Machine::Riscv64;
    let mut bytes = SV39_ROOT.to_vec();
    let offset = note_property(&bytes, b"/interfaces/sv39-root", b"compatible");
    let compatible = b"shuyra,gicv3-irq\0";
    assert_eq!(
        &bytes[offset..offset + compatible.len()],
        b"shuyra,sv39-root\0"
    );
    bytes[offset..offset + compatible.len()].copy_from_slice(compatible);
    let offered = Contract::new(b"shuyra,gicv3-irq", 2, 1);

    assert!(
        ModuleImage::select(&[&bytes], machine, PAGE, offered)
            .unwrap()
            .is_some()
    );
    assert!(
        ModuleImage::select(&[&bytes], machine, PAGE, ROOT)
            .unwrap()
            .is_none()
    );
}

#[test]
fn failed_placement_preserves_the_storage() {
    let (machine, bytes) = IMAGES[0];
    let image = ModuleImage::read(bytes, machine, PAGE).unwrap();
    let length = image.required_length().as_usize().unwrap();
    for (size, start) in [
        (length - 1, VIRTUAL),
        (length, VIRTUAL + 1),
        (length, u64::MAX - (PAGE.get() - 1)),
    ] {
        let mut buffer = vec![MaybeUninit::new(0x5a); size];
        let mut storage = mapped(&mut buffer);
        assert!(matches!(
            image.prepare(&mut storage, InternalAddress::new(start)),
            Err(Error::Range)
        ));
        assert!(
            storage
                .bytes()
                .iter()
                // A rejected placement must leave the initialized sentinels intact.
                .all(|byte| unsafe { byte.assume_init() } == 0x5a)
        );
    }
}
