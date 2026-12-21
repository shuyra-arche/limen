//! Ordinary Cell admission, drainage and release of the original allocation.
use super::{CellId, CellLocator, CellStorage, CellTurn, Disposition, TurnAccess};
use super::{Error, Generation, Plot, RetainedRange, grip};
use crate::utils::allocator::treaty::Retired;
use crate::utils::identity::treaty::LocalPosition;

mod admission;
use admission::Admission;
pub(in crate::basis) use admission::Exit as CareExit;

/// Ordinary registrations and the independently funded exception share
/// protection and a Cell identity. Neither uses capacity from the other.
pub(super) struct GeneralStorage {
    pub(super) record: Option<GeneralRecord>,
    pub(super) grips: grip::Book,
    exception: care::usage::Exception,
}

pub(super) struct GeneralRecord {
    pub(super) plot: Plot,
    pub(super) storage: Material,
    pub(super) admission: Admission<care::Care>,
}

// A maintenance round borrows these same two positions separately.
fn accesses_drained(grips: &grip::Book, exception: &care::usage::Exception) -> bool {
    grips.is_empty() && exception.state.is_none()
}

impl GeneralStorage {
    pub(super) fn new<const N: usize>(storage: &'static mut grip::Pool<N>) -> Result<Self, Error> {
        // The exception follows the ordinary positions in the access key namespace.
        crate::utils::identity::treaty::Slot::new(N).ok_or(Error::Capacity)?;
        let grips = grip::Book::new(storage)?;
        Ok(Self {
            record: None,
            grips,
            exception: LocalPosition {
                generation: None,
                audience: (),
                state: None,
            },
        })
    }

    fn drained(&self) -> bool {
        accesses_drained(&self.grips, &self.exception)
    }

    pub(super) fn record(&self) -> Result<&GeneralRecord, Error> {
        self.record.as_ref().ok_or(Error::Scope)
    }

    pub(super) fn record_mut(&mut self) -> Result<&mut GeneralRecord, Error> {
        self.record.as_mut().ok_or(Error::Scope)
    }
}

pub(super) enum Material {
    Retained(RetainedRange<'static>),
    /// The Cell retains only its physical disposition. All byte uses
    /// require an independently registered View in the Deck.
    Unmapped,
    WithCareReceiver,
}

impl CellLocator {
    pub(in crate::basis) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        self.open_general(&mut self.slot().locked(held)).map(|_| ())
    }

    // Keep the checked generation and admission tied to the same Cell borrow.
    pub(super) fn open_general<'a>(
        self,
        held: &'a mut CellTurn<'_>,
    ) -> Result<&'a mut GeneralStorage, Error> {
        let slot = self.state(held)?.general_mut()?;
        if !slot.record()?.admission.is_open() {
            return Err(Error::Shut);
        }
        Ok(slot)
    }
}

impl Disposition {
    pub(in crate::basis) fn shut_disposition(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let mut cell = self.slot().locked(held);
        self.state(&mut cell)?
            .general_mut()?
            .record_mut()?
            .admission
            .shut()
    }

    /// End the original general physical use only after every registered
    /// access has settled. The caller owns this exact disposition and
    /// retains the original Cell Turn until it publishes the return.
    pub(in crate::basis::material) unsafe fn retire_general(
        &self,
        held: &mut CellTurn<'_>,
    ) -> Result<Retired, Error> {
        let slot = self.state(held)?.general_mut().map_err(|_| Error::Access)?;
        let record = slot.record()?;
        if !slot.drained() || matches!(record.storage, Material::WithCareReceiver) {
            return Err(Error::Access);
        }
        let GeneralRecord {
            plot: allocation, ..
        } = slot.record.take().expect("validated Cell");
        Ok(unsafe { allocation.retire() })
    }
}

impl CellStorage {
    /// Confirm that the original generation no longer owns physical
    /// material. A later instance in the same slot is not this Cell.
    pub(in crate::basis) fn check_retired(
        &self,
        held: &mut TurnAccess<'_>,
        id: CellId,
    ) -> Result<(), Error> {
        if !id.names_storage(self) {
            return Err(Error::Scope);
        }
        let state = held.access(&self.0).ok_or(Error::Scope)?;
        if state.generation == Some(id.generation) && state.is_live() {
            return Err(Error::Access);
        }
        Ok(())
    }
}

mod construction;
pub(super) use construction::GeneralPublication;
pub(in crate::basis) use construction::InitializedCell;
pub(in crate::basis) mod care;
pub(in crate::basis) mod conversion;
pub mod direct;
mod disposition;
pub use disposition::CellReturn;
mod publication;
pub(in crate::basis) use publication::IssueSeal;
pub use publication::{CellObject, CellPublicationId, PreparedCell, PrivateCell};
mod snapshot;
