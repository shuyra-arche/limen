//! Temporary ordinary admission closure of the exact held physical instance.

use super::{
    AccessId, Admission, CellId, CellRef, Error, Generation, Role, State, Storage, TurnAccess,
    conversion::ConversionSource,
};
pub(super) mod access;
mod control;
mod copy;
mod request;
use crate::basis::flat::HeldAt;
pub(in crate::basis) use access::ObservedSlice;
pub use access::{MaintenanceAccess, MaintenanceOutcome, MaintenanceReceiver, MaintenanceSlice};
pub use control::{MaintenanceControl, MaintenanceControlRef};
pub use copy::MaintenanceCopy;
pub use request::{
    MaintenanceReceipt, MaintenanceRequest, MaintenanceRequestId, MaintenanceRequestState,
    MaintenanceResult, PreparedInitialMaintenance,
};

type Control = MaintenanceControl;
type ControlRef = MaintenanceControlRef;

/// Never reused within a Cell instance. A later Holding or maintenance
/// round cannot consume an earlier drain or synchronization decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MaintenanceId {
    pub(super) cell: CellId,
    round: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenanceMode {
    ReadOnly,
    ReadWrite,
}

/// The cursor is actual discovery progress, not the number of live uses.
/// After identifies the exact last canceled or completed exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MaintenancePhase {
    Draining { next: usize },
    Synchronizing { after: Option<AccessId> },
    Quiescent { after: Option<AccessId> },
    Accessing { access: AccessId },
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Maintenance {
    pub(super) id: MaintenanceId,
    at: HeldAt,
    mode: MaintenanceMode,
    pub(super) phase: MaintenancePhase,
    request: MaintenanceRequestId,
    current: ControlRef,
    successor: Option<ControlRef>,
}

fn phase(state: &State) -> MaintenancePhase {
    let Admission::Maintaining(maintenance) = state.cell.as_ref().expect("original Cell").admission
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
        request: MaintenanceRequestId,
        current: impl Into<Control>,
    ) -> Result<MaintenanceId, Error> {
        let current = current.into();
        let offer = request.ready(held, at, self.id, current)?;
        let id = self.preflight_round(held)?;
        self.install_round(
            held,
            Maintenance {
                id,
                at,
                mode: offer.mode,
                phase: MaintenancePhase::Draining { next: 0 },
                request,
                current: current.reference(),
                successor: offer.successor,
            },
        );
        request.start(held, offer, id);
        Ok(id)
    }

    /// Freeze the original Resident for its already accepted close only.
    /// The Flat has validated the current retirement cursor and DELETE
    /// owner. A live grouped settlement MAINTAIN is additionally required.
    pub(in crate::basis) fn begin_maintenance_for_delete(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        request: &'static MaintenanceRequest,
        actor: Control,
    ) -> Result<(MaintenanceRequestId, MaintenanceId), Error> {
        actor.validate_settlement(held, at.flat)?;
        let id = self.preflight_round(held)?;
        let current = actor.reference();
        let request = request.start_for_delete(held, at, id, current)?;
        self.install_round(
            held,
            Maintenance {
                id,
                at,
                mode: MaintenanceMode::ReadOnly,
                phase: MaintenancePhase::Draining { next: 0 },
                request,
                current,
                successor: None,
            },
        );
        Ok((request, id))
    }

    fn preflight_round(self, held: &mut TurnAccess<'_>) -> Result<MaintenanceId, Error> {
        self.check_open(held)?;
        let state = held.access(&self.slot.0).expect("original Cell");
        let accesses = state.accesses.ordinary()?;
        if accesses.exception.is_some() {
            return Err(Error::Access);
        }
        if Generation::next(accesses.exception_generation).is_none() {
            return Err(Error::Exhausted);
        }
        let record = state.cell.as_mut().expect("live Cell");
        if !matches!(record.storage, Storage::Retained(_)) {
            return Err(Error::Access);
        }
        let round = Generation::next(record.last_maintenance).ok_or(Error::Exhausted)?;
        Ok(MaintenanceId {
            cell: self.id,
            round,
        })
    }

    fn install_round(self, held: &mut TurnAccess<'_>, maintenance: Maintenance) {
        let state = held.access(&self.slot.0).expect("original Cell");
        let record = state.cell.as_mut().expect("live Cell");
        record.last_maintenance = Some(maintenance.id.round);
        record.admission = Admission::Maintaining(maintenance);
    }

    pub(in crate::basis) fn check_maintenance_control(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        current: impl Into<Control>,
    ) -> Result<(), Error> {
        let current = current.into();
        let state = self.maintained(held, at, id)?;
        let Admission::Maintaining(maintenance) = state.cell.as_ref().expect("live Cell").admission
        else {
            unreachable!("validated maintenance round");
        };
        if maintenance.current != current.reference() {
            return Err(Error::Scope);
        }
        current.validate(held, at.flat)?;
        Ok(())
    }

    pub(in crate::basis) fn takeover_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        request: MaintenanceRequestId,
        successor: impl Into<Control>,
    ) -> Result<(), Error> {
        let successor = successor.into();
        successor.validate(held, at.flat)?;
        request.check_active(held, at, self.id, id)?;
        let state = self.maintained(held, at, id)?;
        let Admission::Maintaining(maintenance) =
            &mut state.cell.as_mut().expect("live Cell").admission
        else {
            unreachable!("validated maintenance round");
        };
        if maintenance.request != request || maintenance.successor != Some(successor.reference()) {
            return Err(Error::Scope);
        }
        if matches!(maintenance.phase, MaintenancePhase::Accessing { .. }) {
            return Err(Error::Access);
        }
        maintenance.current = successor.reference();
        maintenance.successor = None;
        request.record_takeover(held);
        Ok(())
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
        if matches!(phase(state), MaintenancePhase::Draining { .. }) && state.accesses.is_empty() {
            set_phase(state, MaintenancePhase::Synchronizing { after: None });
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
        after: Option<AccessId>,
    ) -> Result<MaintenancePhase, Error> {
        let state = self.maintained(held, at, id)?;
        if !state.accesses.is_empty() {
            return Err(Error::Access);
        }
        match phase(state) {
            MaintenancePhase::Synchronizing { after: original } if original == after => {
                set_phase(state, MaintenancePhase::Quiescent { after });
                Ok(MaintenancePhase::Quiescent { after })
            }
            MaintenancePhase::Quiescent { after: original } if original == after => {
                Ok(MaintenancePhase::Quiescent { after })
            }
            _ => Err(Error::Access),
        }
    }

    /// Finish only the exact stable round. The Flat caller jointly
    /// verifies its original Holding and the chosen disposition exit.
    pub(in crate::basis) fn finish_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        request: MaintenanceRequestId,
        current: impl Into<Control>,
        release: bool,
    ) -> Result<(), Error> {
        self.check_maintenance_control(held, at, id, current)?;
        let result = if release {
            MaintenanceResult::Released
        } else {
            MaintenanceResult::Opened
        };
        self.finish_maintenance_with_result(held, at, id, after, request, result)
    }

    /// Find the original maintenance exit for an independently accepted
    /// Flat DELETE. A snapshot does not authorize or commit the exit.
    pub(in crate::basis) fn maintenance_exit_for_delete(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
    ) -> Result<Option<(MaintenanceRequestId, MaintenanceId, Option<AccessId>)>, Error> {
        let state = held.access(&self.slot.0).expect("original Cell");
        let record = state.cell.as_ref().ok_or(Error::Scope)?;
        if state.generation != Some(self.id.generation) || record.role != Role::Ordinary {
            return Err(Error::Scope);
        }
        match record.admission {
            Admission::Open | Admission::Shut => Ok(None),
            Admission::Maintaining(maintenance) => {
                if maintenance.id.cell != self.id || maintenance.at != at {
                    return Err(Error::Scope);
                }
                let MaintenancePhase::Quiescent { after } = maintenance.phase else {
                    return Err(Error::Access);
                };
                Ok(Some((maintenance.request, maintenance.id, after)))
            }
        }
    }

    /// Settle the exact stable round for its original Flat's already
    /// accepted DELETE. The Flat must revalidate its Shutting phase and
    /// return receiver in the joint Turn that publishes this result.
    pub(in crate::basis) fn finish_maintenance_for_delete(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        request: MaintenanceRequestId,
    ) -> Result<(), Error> {
        self.finish_maintenance_with_result(
            held,
            at,
            id,
            after,
            request,
            MaintenanceResult::Released,
        )
    }

    fn finish_maintenance_with_result(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        request: MaintenanceRequestId,
        result: MaintenanceResult,
    ) -> Result<(), Error> {
        let taken_over = self.check_exit(held, at, id, after, request)?;
        let state = held.access(&self.slot.0).expect("original Cell");
        state.cell.as_mut().expect("live Cell").admission = match result {
            MaintenanceResult::Opened => Admission::Open,
            MaintenanceResult::Released | MaintenanceResult::Converted => Admission::Shut,
        };
        request.finish(
            held,
            MaintenanceReceipt {
                held: at,
                round: id,
                after,
                result,
                taken_over,
            },
        );
        Ok(())
    }

    fn check_exit(
        self,
        held: &mut TurnAccess<'_>,
        at: HeldAt,
        id: MaintenanceId,
        after: Option<AccessId>,
        request: MaintenanceRequestId,
    ) -> Result<bool, Error> {
        let taken_over = request.check_active(held, at, self.id, id)?;
        let state = self.maintained(held, at, id)?;
        let Admission::Maintaining(maintenance) = state.cell.as_ref().expect("live Cell").admission
        else {
            unreachable!("validated maintenance round");
        };
        if maintenance.request != request {
            return Err(Error::Scope);
        }
        if phase(state) != (MaintenancePhase::Quiescent { after })
            || !state.accesses.is_empty()
            || !matches!(
                state.cell.as_ref().expect("live Cell").storage,
                Storage::Retained(_)
            )
        {
            return Err(Error::Access);
        }
        Ok(taken_over)
    }

    pub(super) fn check_conversion(
        self,
        held: &mut TurnAccess<'_>,
        source: ConversionSource,
    ) -> Result<(), Error> {
        self.check_maintenance_control(held, source.held, source.round, source.control)?;
        self.check_exit(
            held,
            source.held,
            source.round,
            source.after,
            source.request,
        )?;
        Ok(())
    }

    pub(super) fn finish_conversion(self, held: &mut TurnAccess<'_>, source: ConversionSource) {
        self.finish_maintenance_with_result(
            held,
            source.held,
            source.round,
            source.after,
            source.request,
            MaintenanceResult::Converted,
        )
        .expect("preflighted original conversion exit");
    }
}
