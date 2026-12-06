//! Temporary ordinary admission closure of the exact held physical instance.

use super::{
    AccessId, Admission, CellId, CellRef, CellSlot, Error, Generation, OrdinaryMaterial,
    OrdinarySlot, TurnAccess, conversion::ConversionSource,
};
pub(in crate::basis) mod access;

use crate::basis::{
    cage::consent::{IssueId, ReceiveId},
    pend::HoldingIdentity,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) enum ControlRef {
    Holding(HoldingIdentity),
    Issued { receive: ReceiveId, issue: IssueId },
}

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
    Draining {
        next: usize,
    },
    Synchronizing {
        after: Option<AccessId>,
    },
    Quiescent {
        after: Option<AccessId>,
    },
    /// An exception remains registered, including preparation and completed
    /// byte work awaiting settlement. This is not an execution observation.
    Accessing {
        access: AccessId,
    },
}

/// The original Cell's physical maintenance round and visibility boundary.
/// The boundary is initial quiescence or quiescence after one exact access.
#[derive(Clone, Copy)]
pub struct MaintenanceObservation {
    slot: &'static CellSlot,
    round: MaintenanceId,
    after: Option<AccessId>,
}

impl PartialEq for MaintenanceObservation {
    fn eq(&self, other: &Self) -> bool {
        self.round == other.round && self.after == other.after
    }
}

impl Eq for MaintenanceObservation {}

impl MaintenanceObservation {
    pub(crate) fn plan(self, plan: &mut crate::metal::sync::treaty::TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }

    pub(crate) fn quiescent(self, held: &mut TurnAccess<'_>) -> Option<bool> {
        match phase(self.slot.maintained(held, self.round).ok()?) {
            MaintenancePhase::Draining { .. } if self.after.is_none() => Some(false),
            MaintenancePhase::Accessing { access } if self.after == Some(access) => Some(false),
            MaintenancePhase::Synchronizing { after } if self.after == after => Some(false),
            MaintenancePhase::Quiescent { after } if self.after == after => Some(true),
            _ => None,
        }
    }
}

/// Progress between exception uses. An outstanding use is discovered from its
/// independent prepaid exception slot and keeps its exact receiver and generation.
#[derive(Clone, Copy, Eq, PartialEq)]
enum RoundProgress {
    Draining { next: usize },
    Synchronizing { after: Option<AccessId> },
    Quiescent { after: Option<AccessId> },
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Maintenance {
    pub(super) id: MaintenanceId,
    mode: MaintenanceMode,
    progress: RoundProgress,
    current: ControlRef,
}

fn phase(slot: &OrdinarySlot) -> MaintenancePhase {
    let Admission::Maintaining(maintenance) = slot.record().expect("original Cell").admission
    else {
        unreachable!("validated maintenance");
    };
    if let Some(exception) = slot.accesses.exception.current() {
        return MaintenancePhase::Accessing {
            access: exception.id(),
        };
    }
    match maintenance.progress {
        RoundProgress::Draining { next } => MaintenancePhase::Draining { next },
        RoundProgress::Synchronizing { after } => MaintenancePhase::Synchronizing { after },
        RoundProgress::Quiescent { after } => MaintenancePhase::Quiescent { after },
    }
}

fn set_progress(slot: &mut OrdinarySlot, progress: RoundProgress) {
    let Admission::Maintaining(maintenance) =
        &mut slot.record_mut().expect("original Cell").admission
    else {
        unreachable!("validated maintenance");
    };
    maintenance.progress = progress;
}

impl CellSlot {
    fn maintained<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        id: MaintenanceId,
    ) -> Result<&'a mut OrdinarySlot, Error> {
        let state = held.access(&self.0).expect("original Cell");
        if state.generation != Some(id.cell.generation) {
            return Err(Error::Scope);
        }
        let slot = state.ordinary_mut()?;
        match slot.record()?.admission {
            Admission::Maintaining(maintenance) if maintenance.id == id => Ok(slot),
            _ => Err(Error::Scope),
        }
    }
}

impl Maintenance {
    pub(super) fn discovery_position(self) -> Result<usize, Error> {
        match self.progress {
            RoundProgress::Draining { next } => Ok(next),
            _ => Err(Error::Access),
        }
    }

    pub(super) fn acknowledge_discovery(&mut self, position: usize) -> Result<(), Error> {
        let next = self.discovery_position()?;
        if next > position {
            return Ok(());
        }
        if next != position {
            return Err(Error::Scope);
        }
        self.progress = RoundProgress::Draining {
            next: next.checked_add(1).expect("bounded AccessStore cursor"),
        };
        Ok(())
    }

    pub(super) fn initial(cell: CellId, current: ControlRef) -> Self {
        Self {
            id: MaintenanceId {
                cell,
                round: Generation::FIRST,
            },
            mode: MaintenanceMode::ReadWrite,
            progress: RoundProgress::Quiescent { after: None },
            current,
        }
    }
}

/// The physical gate selected by the original owner of the disposition.
pub(in crate::basis) enum MaintenanceExit {
    Open,
    Shut,
}

impl CellRef {
    /// Freeze ordinary admission after the logical owner has preflighted
    /// its original request and receiving position in this Turn.
    pub(in crate::basis) fn begin_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        mode: MaintenanceMode,
        current: ControlRef,
    ) -> Result<MaintenanceId, Error> {
        let id = self.preflight_round(held)?;
        self.install_round(
            held,
            Maintenance {
                id,
                mode,
                progress: RoundProgress::Draining { next: 0 },
                current,
            },
        );
        Ok(id)
    }

    fn preflight_round(self, held: &mut TurnAccess<'_>) -> Result<MaintenanceId, Error> {
        self.check_open(held)?;
        let state = held.access(&self.slot.0).expect("original Cell");
        let slot = state.ordinary()?;
        let accesses = &slot.accesses;
        accesses.exception.next()?;
        let record = slot.record()?;
        if !matches!(record.storage, OrdinaryMaterial::Retained(_)) {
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
        let record = state
            .ordinary_mut()
            .and_then(OrdinarySlot::record_mut)
            .expect("preflighted ordinary Cell");
        record.last_maintenance = Some(maintenance.id.round);
        record.admission = Admission::Maintaining(maintenance);
    }

    pub(in crate::basis) fn check_maintenance_control(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
        current: ControlRef,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        let Admission::Maintaining(maintenance) = state.record().expect("live Cell").admission
        else {
            unreachable!("validated maintenance round");
        };
        if maintenance.current != current {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(in crate::basis) fn takeover_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
        current: ControlRef,
        successor: ControlRef,
    ) -> Result<(), Error> {
        self.check_maintenance_control(held, id, current)?;
        let state = self.maintained(held, id)?;
        if matches!(phase(state), MaintenancePhase::Accessing { .. }) {
            return Err(Error::Access);
        }
        let Admission::Maintaining(maintenance) =
            &mut state.record_mut().expect("live Cell").admission
        else {
            unreachable!("validated maintenance round");
        };
        maintenance.current = successor;
        Ok(())
    }

    fn maintained<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        id: MaintenanceId,
    ) -> Result<&'a mut OrdinarySlot, Error> {
        if self.id != id.cell {
            return Err(Error::Scope);
        }
        self.slot.maintained(held, id)
    }

    pub(in crate::basis) fn quiescence_observation(
        self,
        held: &mut TurnAccess<'_>,
        round: MaintenanceId,
        after: Option<AccessId>,
    ) -> Result<MaintenanceObservation, Error> {
        self.maintained(held, round)?;
        Ok(MaintenanceObservation {
            slot: self.slot,
            round,
            after,
        })
    }

    pub(in crate::basis) fn maintenance_phase(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
    ) -> Result<MaintenancePhase, Error> {
        Ok(phase(self.maintained(held, id)?))
    }

    /// A pass to the end of the original slots does not establish drain.
    /// Only the actual AccessStore becoming empty closes this phase.
    pub(in crate::basis) fn advance_drain(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
    ) -> Result<MaintenancePhase, Error> {
        let state = self.maintained(held, id)?;
        if matches!(phase(state), MaintenancePhase::Draining { .. }) && state.accesses.is_empty() {
            set_progress(state, RoundProgress::Synchronizing { after: None });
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
        id: MaintenanceId,
        after: Option<AccessId>,
    ) -> Result<MaintenancePhase, Error> {
        let state = self.maintained(held, id)?;
        if !state.accesses.is_empty() {
            return Err(Error::Access);
        }
        match phase(state) {
            MaintenancePhase::Synchronizing { after: original } if original == after => {
                set_progress(state, RoundProgress::Quiescent { after });
                Ok(MaintenancePhase::Quiescent { after })
            }
            MaintenancePhase::Quiescent { after: original } if original == after => {
                Ok(MaintenancePhase::Quiescent { after })
            }
            _ => Err(Error::Access),
        }
    }

    /// Observe the local round under the original Cell Turn. The logical
    /// owner must match it to its own request before committing an exit.
    pub(in crate::basis) fn current_maintenance(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<(MaintenanceId, MaintenancePhase)>, Error> {
        let state = held.access(&self.slot.0).expect("original Cell");
        if state.generation != Some(self.id.generation) {
            return Err(Error::Scope);
        }
        let slot = state.ordinary()?;
        match slot.record()?.admission {
            Admission::Maintaining(maintenance) => Ok(Some((maintenance.id, phase(slot)))),
            Admission::Open | Admission::Shut => Ok(None),
        }
    }

    pub(in crate::basis) fn check_maintenance_exit(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
        after: Option<AccessId>,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        if phase(state) != (MaintenancePhase::Quiescent { after })
            || !state.accesses.is_empty()
            || !matches!(
                state.record().expect("live Cell").storage,
                OrdinaryMaterial::Retained(_)
            )
        {
            return Err(Error::Access);
        }
        Ok(())
    }

    /// Check the exact live boundary immediately before changing the gate.
    /// Earlier preflight in the same Turn does not replace this check.
    pub(in crate::basis) fn finish_maintenance_exit(
        self,
        held: &mut TurnAccess<'_>,
        id: MaintenanceId,
        after: Option<AccessId>,
        exit: MaintenanceExit,
    ) -> Result<(), Error> {
        self.check_maintenance_exit(held, id, after)?;
        let state = self
            .maintained(held, id)
            .expect("preflighted physical exit");
        state.record_mut().expect("original Cell").admission = match exit {
            MaintenanceExit::Open => Admission::Open,
            MaintenanceExit::Shut => Admission::Shut,
        };
        Ok(())
    }

    pub(super) fn check_conversion(
        self,
        held: &mut TurnAccess<'_>,
        source: ConversionSource,
    ) -> Result<(), Error> {
        self.check_maintenance_control(held, source.round, source.control)?;
        self.check_maintenance_exit(held, source.round, source.after)
    }

    pub(super) fn finish_conversion(self, held: &mut TurnAccess<'_>, source: ConversionSource) {
        self.finish_maintenance_exit(held, source.round, source.after, MaintenanceExit::Shut)
            .expect("preflighted conversion boundary remains protected");
    }
}
