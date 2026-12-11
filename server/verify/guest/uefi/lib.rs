#![no_std]

use limen_server::metal::platform::boot::treaty as boot_diagnostic;
use limen_server::metal::{
    processor::treaty::{Minor, ProcessorLocalStorage, Stack},
    sync::treaty::turn_capacity,
};

use core::{
    ops::Range,
    ptr,
    sync::atomic::{AtomicPtr, AtomicU64, AtomicUsize, Ordering},
};
use limen_server::entry::boot;
#[cfg(target_arch = "x86_64")]
use limen_server::metal::platform::firmware::uefi::AcpiInput;
use limen_server::metal::platform::firmware::uefi::{DeviceTree as LoaderTree, Loader};
use limen_treaty::model::{ByteLength, PhysicalAddress, PhysicalRange};
use metal::processor::Masking;
#[doc(hidden)]
pub use metal_platform::uefi::ProcessorMasking;
use uefi::{
    Status,
    mem::memory_map::{MemoryMap, MemoryMapRef},
};

const GUARD_WORD: u64 = 0x7bd3_0ca9_e164_58f2;

// Each image supplies its actual selected stack and local nodes. The
// sentinel describes the original admitted stack, not extra stack space.
#[repr(C, align(16))]
pub struct MajorStack<const BYTES: usize> {
    guard: [AtomicU64; 512],
    stack: Stack<BYTES>,
}

impl<const BYTES: usize> MajorStack<BYTES> {
    pub const fn new() -> Self {
        Self {
            guard: [const { AtomicU64::new(GUARD_WORD) }; 512],
            stack: Stack::new(),
        }
    }

    pub const fn stack(&'static self) -> &'static Stack<BYTES> {
        &self.stack
    }
}

/// Read-only description of the test image's original resident material.
pub struct MajorObservation {
    guard: &'static [AtomicU64; 512],
    bytes: usize,
    nodes: usize,
}

impl MajorObservation {
    pub const fn new<const BYTES: usize, const NODES: usize, M: Masking>(
        stack: &'static MajorStack<BYTES>,
        _local: &'static ProcessorLocalStorage<NODES, M>,
    ) -> Self {
        Self {
            guard: &stack.guard,
            bytes: BYTES,
            nodes: NODES,
        }
    }

    fn range(&self) -> Range<usize> {
        let start = ptr::from_ref(self.guard).addr() + core::mem::size_of_val(self.guard);
        start..start.checked_add(self.bytes).expect("original stack range")
    }
}

static OBSERVATION: AtomicPtr<MajorObservation> = AtomicPtr::new(ptr::null_mut());

fn observation() -> &'static MajorObservation {
    let original = OBSERVATION.load(Ordering::Acquire);
    assert!(!original.is_null(), "original guest major material");
    // Only the immutable, resident image observation is published by load.
    unsafe { &*original }
}

/// Detect writes immediately below the actual guest major stack. This
/// remains a diagnostic, not a proof of hardware guard-page isolation.
pub fn check_major_guard() {
    assert!(
        observation()
            .guard
            .iter()
            .all(|word| word.load(Ordering::Relaxed) == GUARD_WORD),
        "guest major stack boundary overwritten"
    );
}

/// The standard guest major material is selected at the actual entry.
#[macro_export]
macro_rules! load_major {
    ($prepare:expr, $bytes:expr, $nodes:expr) => {{
        static STACK: $crate::MajorStack<{ $bytes }> = $crate::MajorStack::new();
        static LOCAL: limen_server::metal::processor::treaty::ProcessorLocalStorage<
            { $nodes },
            $crate::ProcessorMasking,
        > = limen_server::metal::processor::treaty::ProcessorLocalStorage::with_idle(
            limen_server::metal::sync::treaty::Supply::new(),
        );
        static MATERIAL: limen_server::metal::platform::boot::treaty::MajorMaterial =
            limen_server::metal::platform::boot::treaty::MajorMaterial::new(STACK.stack(), &LOCAL);
        static OBSERVATION: $crate::MajorObservation =
            $crate::MajorObservation::new(&STACK, &LOCAL);
        assert_eq!(STACK.stack().range(), $crate::major_range(&OBSERVATION));
        $crate::load($prepare, &MATERIAL, &OBSERVATION)
    }};
}

pub fn major_range(original: &MajorObservation) -> Range<usize> {
    original.range()
}

static TARGET: AtomicUsize = AtomicUsize::new(usize::MAX);

#[cfg(target_arch = "x86_64")]
pub mod q35;
#[cfg(target_arch = "aarch64")]
#[path = "virt.rs"]
mod virt;
#[cfg(target_arch = "x86_64")]
use q35 as board;
#[cfg(target_arch = "aarch64")]
use virt as board;

#[cfg(target_arch = "aarch64")]
pub use board::terminal_registers;
pub use board::{inspect, inspect_started, processor};

pub fn target() -> usize {
    let target = TARGET.load(Ordering::Acquire);
    assert_ne!(target, usize::MAX, "no qualified minor on this machine");
    target
}

pub fn check_minor(minor: &Minor, processor: usize) {
    assert_eq!(processor, target());
    assert_eq!(processor, board::processor());
    let sp: usize;
    unsafe {
        #[cfg(target_arch = "aarch64")]
        core::arch::asm!("mov {},sp",out(reg) sp, options(nostack,nomem));
        #[cfg(target_arch = "x86_64")]
        core::arch::asm!("mov {},rsp",out(reg) sp, options(nostack,nomem));
    }
    assert!(
        minor.ready() && minor.stack_range().contains(&sp) && !observation().range().contains(&sp)
    );
}

pub fn load(
    prepare: impl FnOnce() -> Result<(), Status>,
    material: &'static boot_diagnostic::MajorMaterial,
    original: &'static MajorObservation,
) -> Status {
    // One actual guest boot, before the native stack becomes active.
    assert!(
        OBSERVATION
            .compare_exchange(
                ptr::null_mut(),
                ptr::from_ref(original).cast_mut(),
                Ordering::Release,
                Ordering::Relaxed,
            )
            .is_ok()
    );
    let loaded = match uefi::boot::open_protocol_exclusive::<uefi::proto::loaded_image::LoadedImage>(
        uefi::boot::image_handle(),
    ) {
        Ok(loaded) => loaded,
        Err(error) => return error.status(),
    };
    let (base, size) = loaded.info();
    drop(loaded);
    let start = PhysicalAddress::new(base.addr() as u64);
    let Some(image) = start.range(ByteLength::new(size)) else {
        return Status::COMPROMISED_DATA;
    };
    let board = match board::capture() {
        Ok(input) => input,
        Err(status) => {
            uefi::println!("Board input: {status:?}");
            return status;
        }
    };
    if let Err(status) = prepare() {
        uefi::println!("Guest preparation: {status:?}");
        return status;
    }
    #[cfg(target_arch = "x86_64")]
    let rsdp = match board::acpi_root() {
        Some(address) => address,
        None => return Status::NOT_FOUND,
    };
    let map = unsafe { uefi::boot::exit_boot_services(None) };
    #[cfg(target_arch = "x86_64")]
    let read_acpi = |physical: PhysicalRange| {
        use uefi::mem::memory_map::MemoryType;
        // This loader keeps ACPI Reclaim and NVS pages identity-mapped and
        // unmodified. Nothing in that window is freed or handed to Limen RAM.
        let start = physical.start().get();
        let end = physical.end().get();
        let source = map.entries().find(|descriptor| {
            matches!(
                descriptor.ty,
                MemoryType::ACPI_RECLAIM | MemoryType::ACPI_NON_VOLATILE
            ) && descriptor.phys_start <= start
                && descriptor
                    .page_count
                    .checked_mul(uefi::boot::PAGE_SIZE as u64)
                    .and_then(|length| descriptor.phys_start.checked_add(length))
                    .is_some_and(|limit| end <= limit)
        })?;
        let length = usize::try_from(end - start).ok()?;
        let address = usize::try_from(start).ok()?;
        if address == 0 || length > isize::MAX as usize || source.virt_start != 0 {
            return None;
        }
        Some(unsafe {
            core::slice::from_raw_parts(core::ptr::with_exposed_provenance(address), length)
        })
    };
    let meta = map.meta();
    let input = Loader {
        image,
        descriptors: map.buffer(),
        stride: meta.desc_size,
        version: meta.desc_version,
        // The selected test configurations admit at most 512 descriptors.
        descriptor_limit: 512,
        device_tree: board.map(LoaderTree::Memory),
        #[cfg(target_arch = "x86_64")]
        acpi: Some(AcpiInput {
            rsdp,
            read: &read_acpi,
        }),
        #[cfg(target_arch = "aarch64")]
        acpi: None,
    };
    unsafe { boot_diagnostic::major(board::processor(), &input, &board::TERMINAL, material) }
}

pub fn extent(start: u64, end: u64) -> PhysicalRange {
    PhysicalRange::new(PhysicalAddress::new(start), PhysicalAddress::new(end)).unwrap()
}

pub fn check_handoff<'a>(boot: &boot::Boot<'a>, minor: Option<&Minor>) -> MemoryMapRef<'a> {
    assert_eq!(boot.processor(), board::processor());
    let map = boot.firmware_map().expect("final UEFI map");
    let early = boot.exclusions();
    let major = boot.stack_range();
    assert_eq!(major, observation().range());
    check_major_guard();
    assert_eq!(turn_capacity(), Some(observation().nodes));
    let image = boot.image();
    if let Some(minor) = minor {
        let minor = minor.stack_range();
        assert!(image.covers(extent(minor.start as u64, minor.end as u64)));
        assert!(major.end <= minor.start || minor.end <= major.start);
        assert!(minor.start.is_multiple_of(16) && minor.end.is_multiple_of(16));
    }
    assert!(
        early
            .entries()
            .any(|entry| entry.occupant == boot::Occupant::MajorStack
                && entry.physical == extent(major.start as u64, major.end as u64))
    );
    assert!(
        early.entries().any(
            |entry| entry.occupant == boot::Occupant::TrapStack && image.covers(entry.physical)
        )
    );
    let descriptors = map.descriptors().as_ptr_range();
    assert!(
        early
            .entries()
            .any(|entry| entry.occupant == boot::Occupant::FirmwareMap
                && entry.physical
                    == extent(
                        descriptors.start.addr() as u64,
                        descriptors.end.addr() as u64
                    ))
    );
    if let Some(tree) = boot.device_tree() {
        assert!(
            early
                .entries()
                .any(|entry| entry.occupant == boot::Occupant::DeviceTree
                    && entry.physical == extent(tree.start as u64, tree.end as u64))
        );
    }
    let target = TARGET.load(Ordering::Acquire);
    if target != usize::MAX {
        assert_ne!(target, boot.processor());
    } else {
        assert!(minor.is_none(), "minor material without a startup target");
    }
    #[cfg(target_arch = "x86_64")]
    board::check_discovery(boot, (target != usize::MAX).then_some(target));
    check_descriptors(map)
}

fn check_descriptors(
    map: limen_server::metal::platform::firmware::treaty::map::FirmwareMap<'_>,
) -> MemoryMapRef<'_> {
    let view = MemoryMapRef::new(
        map.descriptors(),
        uefi::mem::memory_map::MemoryMapMeta {
            map_size: map.descriptors().len(),
            desc_size: map.stride(),
            desc_version: map.version(),
            map_key: Default::default(),
        },
    )
    .unwrap();
    assert_eq!(map.regions().len(), view.entries().count());
    assert!(map.regions().any(|r| r.kind == 7));
    for (region, descriptor) in map.regions().zip(view.entries()) {
        assert_eq!(region.physical.start().get(), descriptor.phys_start);
        assert_eq!(
            region.physical.end().get(),
            descriptor
                .phys_start
                .checked_add(descriptor.page_count.checked_mul(4096).unwrap())
                .unwrap()
        );
        assert_eq!(
            region.kind == 7,
            descriptor.ty == uefi::mem::memory_map::MemoryType::CONVENTIONAL
        );
    }
    view
}

pub fn report_panic(info: &core::panic::PanicInfo) -> ! {
    use core::fmt::Write;
    if let Some(mut console) = boot_diagnostic::console() {
        let _ = writeln!(console, "FAIL UEFI platform boot: {info}");
    }
    boot_diagnostic::shutdown(false)
}
