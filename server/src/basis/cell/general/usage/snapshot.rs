//! Bounded reads of an immutable Cell owned by a private payload Flat.
use crate::basis::cell::{
    Admission, ByteRange, CellId, CellLocator, CellPermit, Error, GeneralMaterial, Rights, Slice,
    TurnAccess,
};

impl CellPermit {
    /// Immutable geometry only. The issued byte ceiling can be much shorter
    /// than the original allocation, which stays intact until retirement.
    pub(in crate::basis) fn snapshot_slice(&self) -> Slice {
        Slice {
            cell: self.cell.id(),
            bytes: self.range,
        }
    }

    pub(in crate::basis) fn allocation_length(&self) -> metal::model::ByteLength {
        self.cell.physical().length()
    }

    pub(in crate::basis) fn snapshot_window(mut self, range: ByteRange) -> Result<Self, Error> {
        if self.rights != Rights::READ || !self.range.covers(range) {
            return Err(Error::Scope);
        }
        self.range = range;
        Ok(self)
    }

    pub(in crate::basis) fn check_snapshot(
        self,
        id: CellId,
        range: ByteRange,
    ) -> Result<(), Error> {
        if self.cell.id() != id {
            return Err(Error::Scope);
        }
        self.snapshot_window(range).map(|_| ())
    }
}

impl CellLocator {
    /// The payload owner has checked its original private Slot and the
    /// read authority in this same Turn. No borrowed storage escapes it.
    pub(in crate::basis) fn read_snapshot(
        self,
        held: &mut TurnAccess<'_>,
        permit: CellPermit,
        range: ByteRange,
        output: &mut [u8],
    ) -> Result<(), Error> {
        permit.check_snapshot(self.id(), range)?;
        if range.length().as_usize() != Some(output.len()) {
            return Err(Error::Scope);
        }
        let mut cell = self.slot().locked(held);
        let record = self.state(&mut cell)?.general()?.record()?;
        if record.admission.state != Admission::Open {
            return Err(Error::Shut);
        }
        let GeneralMaterial::Retained(storage) = &record.storage else {
            return Err(Error::Access);
        };
        // The snapshot has only a READ ceiling, and the original private
        // Flat and physical Cell remain protected throughout this effect.
        unsafe {
            storage
                .bytes_in(range)
                .ok_or(Error::Scope)?
                .read_into(output)
        };
        Ok(())
    }
}
