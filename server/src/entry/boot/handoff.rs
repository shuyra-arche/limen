use super::acpi::Acpi;
use super::{DtbMemory, FirmwareMap, FirmwareRegion, devicetree, physical::Exclusions};
use core::ops::Range;
use metal::boot::handoff::Descriptions;
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use metal::boot::treaty::Admission;
use metal::model::PhysicalRange;
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
use metal::processor::treaty::Major;
use metal::processor::treaty::ProcessorId;

/// One founding qualification from the trusted major handoff. Its recipient
/// supplies the actual Cage storage. It grants no memory allocation rights.
#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
#[must_use]
pub struct RootCageSeed(());

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
impl RootCageSeed {
    /// Establish the trusted image's root in its prepaid namespace. Failed
    /// admission returns the same unspent seed for use after recovery.
    pub fn publish(
        self,
        storage: &'static crate::basis::cage::CageStorage,
    ) -> Result<crate::basis::cage::CageOwner, (Self, crate::basis::cage::Error)> {
        storage.create().map_err(|error| (self, error))
    }
}

/// Facts and one-time construction qualifications admitted on the major CPU.
pub struct Boot<'a> {
    processor: ProcessorId,
    image: PhysicalRange,
    descriptions: &'a Descriptions<'a>,
    firmware_map: Option<FirmwareMap<'a>>,
    map_storage: Option<PhysicalRange>,
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    physical_stacks: [PhysicalRange; 2],
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    terminal: metal::processor::treaty::Terminal,
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    stack: Range<usize>,
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    major: Option<Major>,
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    root_cage: Option<RootCageSeed>,
}

impl<'a> Boot<'a> {
    pub fn processor(&self) -> usize {
        self.processor.get()
    }

    pub fn image(&self) -> PhysicalRange {
        self.image
    }

    /// The terminal operations supplied by the trusted platform handoff.
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub const fn terminal(&self) -> metal::processor::treaty::Terminal {
        self.terminal
    }

    /// The ordinary stack supplied by the trusted image for the major CPU.
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub fn stack_range(&self) -> Range<usize> {
        self.stack.clone()
    }

    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub(super) fn physical_stacks(&self) -> [PhysicalRange; 2] {
        self.physical_stacks
    }

    /// Transfer the original native construction relation to its consumer.
    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub fn take_major(&mut self) -> Option<Major> {
        self.major.take()
    }

    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    pub fn take_root_cage_seed(&mut self) -> Option<RootCageSeed> {
        self.root_cage.take()
    }

    #[cfg_attr(
        not(any(limen_handoff = "sbi", limen_handoff = "uefi", test)),
        expect(dead_code, reason = "native entry supplies the original stack ranges")
    )]
    pub(crate) fn exclusions_for(
        &self,
        major: PhysicalRange,
        trap: PhysicalRange,
    ) -> Exclusions<'_> {
        Exclusions::new(
            self.image(),
            major,
            trap,
            self.descriptions.device_tree_physical,
            self.firmware_map(),
            self.map_storage,
            self.descriptions.memory.as_ref(),
        )
        .with_acpi(self.acpi())
    }

    pub fn device_tree(&self) -> Option<Range<usize>> {
        let bytes = self.descriptions.device_tree?.bytes().as_ptr_range();
        Some(bytes.start.addr()..bytes.end.addr())
    }

    /// The validated, retained hardware description in its original scope.
    pub fn device_tree_description(&self) -> Option<devicetree::DeviceTree<'a>> {
        self.descriptions.device_tree
    }

    /// CPU scope already checked at the SBI handoff.
    #[cfg(limen_handoff = "sbi")]
    pub fn riscv_cpus(&self) -> &'a metal::processor::treaty::RiscvCpus<'a> {
        self.descriptions
            .cpus
            .as_ref()
            .expect("admitted SBI CPU scope")
    }

    /// Services probed and retained at this image's SBI handoff.
    #[cfg(limen_handoff = "sbi")]
    pub fn sbi_services(&self) -> metal::firmware::treaty::sbi::SbiServices {
        self.descriptions.sbi.expect("admitted SBI services")
    }

    pub fn acpi(&self) -> Option<&'a Acpi<'a>> {
        self.descriptions.acpi.as_ref()
    }

    pub fn firmware_map(&self) -> Option<FirmwareMap<'a>> {
        self.firmware_map
    }

    /// RAM and reservations from a DTB supplied as a memory description.
    pub fn dtb_memory(&self) -> Option<&'a DtbMemory> {
        self.descriptions
            .memory
            .as_ref()
            .filter(|memory| memory.ram().next().is_some())
    }

    /// Compare DTB RAM with the final UEFI map when both were supplied.
    /// The iterator gives unreserved whole pages corroborated by both
    /// descriptions. Live storage and access retirement still need checking.
    /// An empty iterator means the two descriptions yield no such pages.
    pub fn conventional_ram(&self) -> Option<impl Iterator<Item = FirmwareRegion> + '_> {
        Some(super::regions::conventional_ram(
            self.firmware_map.as_ref()?,
            self.dtb_memory()?,
        ))
    }

    #[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
    /// Direct receiver for standalone inspection images. Server workloads
    /// enter through `boot::major` and never receive this owning value.
    pub fn from_major(admission: Admission<'a>) -> Self {
        let physical_stacks = admission.physical_stacks();
        Self {
            processor: admission.processor,
            image: admission.facts.image,
            firmware_map: admission.facts.firmware_map,
            map_storage: admission.facts.map_storage,
            descriptions: admission.descriptions,
            terminal: admission.terminal,
            stack: admission.stack,
            physical_stacks,
            major: Some(admission.major),
            root_cage: Some(RootCageSeed(())),
        }
    }

    #[cfg(all(test, not(any(limen_handoff = "sbi", limen_handoff = "uefi"))))]
    pub(crate) fn new(
        processor: usize,
        image: PhysicalRange,
        firmware_map: Option<FirmwareMap<'a>>,
        descriptions: &'a Descriptions<'a>,
    ) -> Self {
        Self {
            processor: ProcessorId::new(processor),
            image,
            firmware_map,
            descriptions,
            map_storage: None,
        }
    }
}
