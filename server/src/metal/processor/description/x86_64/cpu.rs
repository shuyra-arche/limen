//! Physical CPU identities from original MADT records and CPUID.

use super::super::cpu::Cpu;
use crate::metal::platform::description::treaty::acpi::{Madt, Processor, Record, Table};

pub(in crate::metal::processor) const INITIAL_APIC_SHIFT: u32 = 24;

/// Interpret CPUID.1.EBX's initial eight-bit APIC ID. This value alone
/// does not establish a live Processor or qualify x2APIC topology.
pub const fn initial_apic_id(ebx: u32) -> u8 {
    (ebx >> INITIAL_APIC_SHIFT) as u8
}

/// Standard or vendor-specific CPUID topology leaf, subleaf zero.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum TopologyLeaf {
    Extended = 0x0b,
    VersionTwo = 0x1f,
    Amd = 0x8000_0026,
}

/// The original supplied CPUID identity observation. Native code establishes
/// availability before reading a leaf; this description does not probe it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentitySource {
    Topology {
        leaf: TopologyLeaf,
        registers: [u32; 4],
    },
    /// AMD CPUID.8000001EH, with TopologyExtensions established by the reader.
    AmdExtended([u32; 4]),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    MalformedTopology,
}

/// A described full-width APIC identity, independent of controller mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExtendedIdentity {
    source: IdentitySource,
    id: u32,
}

impl ExtendedIdentity {
    /// Distinguish an unavailable topology level from a contradictory one.
    /// The register order is EAX, EBX, ECX, EDX.
    pub const fn describe(source: IdentitySource) -> Result<Option<Self>, Error> {
        let id = match source {
            IdentitySource::Topology { registers, .. } => {
                let [_, count, level, id] = registers;
                let count = count & 0xffff;
                let kind = (level >> 8) & 0xff;
                if count == 0 && kind == 0 {
                    return Ok(None);
                }
                if count == 0 || kind == 0 || level & 0xff != 0 {
                    return Err(Error::MalformedTopology);
                }
                id
            }
            IdentitySource::AmdExtended([id, ..]) => id,
        };
        Ok(Some(Self { source, id }))
    }

    pub const fn source(self) -> IdentitySource {
        self.source
    }

    pub const fn id(self) -> u32 {
        self.id
    }
}

/// The existing legacy profile may name only the exact initial eight-bit ID.
/// A supplied full-width observation must agree without truncation.
pub const fn legacy_apic_id(ebx: u32, extended: Option<ExtendedIdentity>) -> Option<u8> {
    let initial = initial_apic_id(ebx);
    match extended {
        Some(identity) if identity.id() != initial as u32 => None,
        _ => Some(initial),
    }
}

/// Original ACPI source and its validated processor record. The record
/// describes a CPU; it does not establish the current local APIC mode.
#[derive(Clone, Copy, Debug)]
pub struct Source<'a> {
    table: Table<'a>,
    record: Record<'a>,
    processor: Processor,
}

impl<'a> Source<'a> {
    pub const fn table(self) -> Table<'a> {
        self.table
    }

    pub const fn record(self) -> Record<'a> {
        self.record
    }

    pub const fn processor(self) -> Processor {
        self.processor
    }
}

impl<'a> Cpu<Source<'a>> {
    pub const fn source(&self) -> Source<'a> {
        *self.origin()
    }

    pub const fn uid(&self) -> u32 {
        match self.origin().processor() {
            Processor::Apic { uid, .. } => uid as u32,
            Processor::X2Apic { uid, .. } => uid,
            Processor::Gicc { .. } => unreachable!(),
        }
    }

    pub const fn online_capable(&self) -> bool {
        self.origin().processor().online_capable()
    }
}

/// The usable x86 identity declarations of one already validated MADT.
/// Absent placeholders remain in the original table, not in this CPU scope.
/// MADT admission has already checked bounds and duplicate usable identities.
pub struct X86Cpus<'a> {
    madt: Madt<'a>,
}

impl<'a> X86Cpus<'a> {
    pub const fn read(madt: Madt<'a>) -> Self {
        Self { madt }
    }

    pub const fn source(&self) -> Table<'a> {
        self.madt.table()
    }

    pub fn cpu(&self, identity: u64) -> Option<Cpu<Source<'a>>> {
        self.candidates().find(|cpu| cpu.id() == identity)
    }

    pub fn candidates(&self) -> impl Iterator<Item = Cpu<Source<'a>>> + 'a {
        let table = self.source();
        self.madt.records().filter_map(move |record| {
            let processor = record.processor()?;
            if !processor.enabled() && !processor.online_capable() {
                return None;
            }
            let identity = u64::from(processor.apic_id()?);
            let source = Source {
                table,
                record,
                processor,
            };
            Some(Cpu::new(source, identity, processor.enabled()))
        })
    }

    /// Membership in the boot-enabled legacy APIC description, not
    /// permission to operate the native local or I/O APIC.
    pub fn enabled_local_apic(&self, identity: u8) -> bool {
        self.cpu(u64::from(identity)).is_some_and(|cpu| {
            cpu.enabled() && matches!(cpu.source().processor(), Processor::Apic { .. })
        })
    }
}
