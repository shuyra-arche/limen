//! Select validated, unambiguous table bindings in one ACPI source.

use super::super::acpi::{ivrs, mcfg};
use limen_treaty::model::PhysicalRange;

pub use super::super::acpi::{
    Acpi, Dmar, Error, Hpet, IoApic, Ivhd, Madt, Polarity, Processor, Record, RemappingUnit,
    SourceOverride, Table, Trigger,
};

impl<'a> Acpi<'a> {
    /// Resolve the complete ECAM page of one PCI function in an unambiguous
    /// firmware allocation. The caller separately proves routing and ownership.
    pub fn pci_ecam_function(
        &self,
        segment: u16,
        requester: u16,
    ) -> Result<Option<PhysicalRange>, Error> {
        match self.unique_v1_table(*b"MCFG")? {
            Some(table) => mcfg::function(table, segment, requester),
            None => Ok(None),
        }
    }

    pub fn dmar(&self) -> Result<Option<Dmar<'a>>, Error> {
        self.unique_v1_table(*b"DMAR")?
            .map(Dmar::validate)
            .transpose()
    }

    pub fn hpet(&self) -> Result<Option<Hpet<'a>>, Error> {
        self.unique_v1_table(*b"HPET")?
            .map(Hpet::validate)
            .transpose()
    }

    pub fn ivhd(&self) -> Result<Option<Ivhd<'a>>, Error> {
        self.unique_v1_table(*b"IVRS")?
            .map(|table| ivrs::decode(table.bytes()))
            .transpose()
    }

    fn unique_v1_table(&self, signature: [u8; 4]) -> Result<Option<Table<'a>>, Error> {
        let mut tables = self.tables().filter(|table| table.signature() == signature);
        let Some(table) = tables.next() else {
            return Ok(None);
        };
        if tables.next().is_some() {
            return Err(Error::DuplicateTable);
        }
        if table.revision() != 1 {
            return Err(Error::UnsupportedRevision);
        }
        Ok(Some(table))
    }
}
