//! Temporary ordinary admission closure of the exact held physical instance.

use super::{Admission, CellId, CellRef, Error, Generation, Role, State, Storage, TurnAccess};
use crate::basis::flat::HeldAt;

/// Never reused within a Cell instance. A later Holding or maintenance
/// round cannot consume an earlier drain or synchronization decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaintenanceId {
    pub(super) cell: CellId,
    round: Generation,
}

/// This initial coherent-RAM profile has no maintenance byte exceptions.
/// The cursor is actual discovery progress, not the number of live uses.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenancePhase {
    Draining { next: usize },
    Synchronizing,
    Quiescent,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Maintenance {
    pub(super) id: MaintenanceId,
    at: HeldAt,
    pub(super) phase: MaintenancePhase,
}

fn phase(state: &State) -> MaintenancePhase {
    let Admission::Maintaining(maintenance) =
        state.cell.as_ref().expect("original Cell").admission
    else {
        unreachable!("validated maintenance");
    };
    maintenance.phase
}

fn set_phase(state: &mut State, phase: MaintenancePhase) {
    let Admission::Maintaining(maintenance) =
        &mut state.cell.as_mut().expect("original Cell").admission
    else {
        unreachable!("validated maintenance");
    };
    maintenance.phase = phase;
}

impl CellRef {
    pub(in crate::basis) fn begin_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
    ) -> Result<MaintenanceId, Error> {
        self.check_open(held)?;
        let state = held.access(&self.slot.0).expect("original Cell");
        let record = state.cell.as_mut().expect("live Cell");
        if !matches!(record.storage, Storage::Retained(_)) {
            return Err(Error::Access);
        }
        let round = Generation::next(record.last_maintenance).ok_or(Error::Exhausted)?;
        let id = MaintenanceId { cell: self.id, round };
        record.last_maintenance = Some(round);
        record.admission = Admission::Maintaining(Maintenance {
            id,
            at,
            phase: MaintenancePhase::Draining { next: 0 },
        });
        Ok(id)
    }

    fn maintained<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
    ) -> Result<&'a mut State, Error> {
        let state = held.access(&self.slot.0).expect("original Cell");
        if self.id != id.cell || state.generation != Some(id.cell.generation) {
            return Err(Error::Scope);
        }
        let record = state.cell.as_ref().ok_or(Error::Scope)?;
        if record.role != Role::Ordinary {
            return Err(Error::Scope);
        }
        match record.admission {
            Admission::Maintaining(maintenance) if maintenance.id == id && maintenance.at == at => {
                Ok(state)
            }
            _ => Err(Error::Scope),
        }
    }

    pub(in crate::basis) fn maintenance_phase(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
    ) -> Result<MaintenancePhase, Error> {
        Ok(phase(self.maintained(held, at, id)?))
    }

    /// A pass to the end of the original slots does not establish drain.
    /// Only the actual AccessStore becoming empty closes this phase.
    pub(in crate::basis) fn advance_drain(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
    ) -> Result<MaintenancePhase, Error> {
        let state = self.maintained(held, at, id)?;
        if matches!(phase(state), MaintenancePhase::Draining { .. })
            && state.accesses.is_empty()
        {
            set_phase(state, MaintenancePhase::Synchronizing);
        }
        Ok(phase(state))
    }

    /// Publish only the original matching synchronization after the
    /// actual qualified local coherent-RAM barrier outside the Turn.
    ///
    /// # Safety
    /// The caller completed the required visibility ordering and excluded
    /// all other physical access to this exact extent. No device or remote
    /// access or noncoherent alias may be inferred from the barrier.
    pub(in crate::basis) unsafe fn finish_synchronization(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
    ) -> Result<MaintenancePhase, Error> {
        let state = self.maintained(held, at, id)?;
        if !state.accesses.is_empty() {
            return Err(Error::Access);
        }
        match phase(state) {
            MaintenancePhase::Synchronizing => {
                set_phase(state, MaintenancePhase::Quiescent);
                Ok(MaintenancePhase::Quiescent)
            }
            MaintenancePhase::Quiescent => Ok(MaintenancePhase::Quiescent),
            MaintenancePhase::Draining { .. } => Err(Error::Access),
        }
    }

    /// Finish only the exact stable round. The Flat caller jointly
    /// verifies its original Holding and the chosen disposition exit.
    pub(in crate::basis) fn finish_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        release: bool,
    ) -> Result<(), Error> {
        let state = self.maintained(held, at, id)?;
        if phase(state) != MaintenancePhase::Quiescent || !state.accesses.is_empty() {
            return Err(Error::Access);
        }
        state.cell.as_mut().expect("live Cell").admission =
            if release { Admission::Shut } else { Admission::Open };
        Ok(())
    }
}
