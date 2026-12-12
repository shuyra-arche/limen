//! Temporary ordinary admission closure of the exact held physical instance.

use super::usage::OrdinaryAccesses;
use crate::basis::cell::{
    Admission, CellId, CellLocator, CellStorage, Error, GeneralMaterial, Generation, TurnAccess,
    UseId, conversion::ConversionSource,
};

pub(in crate::basis) mod usage;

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
pub struct CareId {
    pub(in crate::basis::cell) cell: CellId,
    round: Generation,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CareMode {
    ReadOnly,
    ReadWrite,
}

/// The cursor is actual discovery progress, not the number of live uses.
/// After identifies the exact last canceled or completed exception.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CarePhase {
    Draining {
        next: usize,
    },
    Synchronizing {
        after: Option<UseId>,
    },
    Quiescent {
        after: Option<UseId>,
    },
    /// An exception remains registered, including preparation and completed
    /// byte work awaiting settlement. This is not an execution observation.
    Accessing {
        access: UseId,
    },
}

/// The original Cell's physical maintenance round and visibility boundary.
/// The boundary is initial quiescence or quiescence after one exact access.
#[derive(Clone, Copy)]
pub struct CareObservation {
    slot: &'static CellStorage,
    round: CareId,
    after: Option<UseId>,
}

impl PartialEq for CareObservation {
    fn eq(&self, other: &Self) -> bool {
        self.round == other.round && self.after == other.after
    }
}

impl Eq for CareObservation {}

impl CareObservation {
    pub(crate) fn plan(self, plan: &mut crate::utils::sync::treaty::TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }

    pub(crate) fn quiescent(self, held: &mut TurnAccess<'_>) -> Option<bool> {
        match self.slot.maintained(held, self.round).ok()?.phase() {
            CarePhase::Draining { .. } if self.after.is_none() => Some(false),
            CarePhase::Accessing { access } if self.after == Some(access) => Some(false),
            CarePhase::Synchronizing { after } if self.after == after => Some(false),
            CarePhase::Quiescent { after } if self.after == after => Some(true),
            _ => None,
        }
    }
}

/// Progress between exception uses. An outstanding use is discovered from its
/// independent prepaid exception slot and keeps its exact receiver and generation.
#[derive(Clone, Copy, Eq, PartialEq)]
enum RoundProgress {
    Draining { next: usize },
    Synchronizing { after: Option<UseId> },
    Quiescent { after: Option<UseId> },
}
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::cell) struct Care {
    pub(in crate::basis::cell) id: CareId,
    mode: CareMode,
    progress: RoundProgress,
    current: ControlRef,
}

/// The original, validated round and the only local facts used by Care.
struct Maintained<'a> {
    care: &'a mut Care,
    material: &'a mut GeneralMaterial,
    accesses: &'a mut OrdinaryAccesses,
}

fn phase(care: &Care, accesses: &OrdinaryAccesses) -> CarePhase {
    if let Some(exception) = accesses.exception.current() {
        return CarePhase::Accessing {
            access: exception.id(),
        };
    }
    match care.progress {
        RoundProgress::Draining { next } => CarePhase::Draining { next },
        RoundProgress::Synchronizing { after } => CarePhase::Synchronizing { after },
        RoundProgress::Quiescent { after } => CarePhase::Quiescent { after },
    }
}

impl Maintained<'_> {
    fn phase(&self) -> CarePhase {
        phase(self.care, self.accesses)
    }

    fn check_control(&self, current: ControlRef) -> Result<(), Error> {
        if self.care.current == current {
            Ok(())
        } else {
            Err(Error::Scope)
        }
    }
}

impl CellStorage {
    fn maintained<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        id: CareId,
    ) -> Result<Maintained<'a>, Error> {
        let state = held.access(&self.0).expect("original Cell");
        if state.generation != Some(id.cell.generation) {
            return Err(Error::Scope);
        }
        let slot = state.ordinary_mut()?;
        let record = slot.record.as_mut().ok_or(Error::Scope)?;
        match &mut record.admission {
            Admission::Maintaining(care) if care.id == id => Ok(Maintained {
                care,
                material: &mut record.storage,
                accesses: &mut slot.accesses,
            }),
            _ => Err(Error::Scope),
        }
    }
}

impl Care {
    pub(in crate::basis::cell) fn discovery_position(self) -> Result<usize, Error> {
        match self.progress {
            RoundProgress::Draining { next } => Ok(next),
            _ => Err(Error::Access),
        }
    }

    pub(in crate::basis::cell) fn acknowledge_discovery(
        &mut self,
        position: usize,
    ) -> Result<(), Error> {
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

    pub(in crate::basis::cell) fn initial(cell: CellId, current: ControlRef) -> Self {
        Self {
            id: CareId {
                cell,
                round: Generation::FIRST,
            },
            mode: CareMode::ReadWrite,
            progress: RoundProgress::Quiescent { after: None },
            current,
        }
    }
}

/// The physical gate selected by the original owner of the disposition.
pub(in crate::basis) enum CareExit {
    Open,
    Shut,
}

impl CellLocator {
    /// Freeze ordinary admission after the logical owner has preflighted
    /// its original request and receiving position in this Turn.
    pub(in crate::basis) fn begin_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        mode: CareMode,
        current: ControlRef,
    ) -> Result<CareId, Error> {
        let id = self.preflight_round(held)?;
        self.install_round(
            held,
            Care {
                id,
                mode,
                progress: RoundProgress::Draining { next: 0 },
                current,
            },
        );
        Ok(id)
    }

    fn preflight_round(self, held: &mut TurnAccess<'_>) -> Result<CareId, Error> {
        self.check_open(held)?;
        let state = held.access(&self.slot.0).expect("original Cell");
        let slot = state.ordinary()?;
        let accesses = &slot.accesses;
        accesses.exception.next()?;
        let record = slot.record()?;
        if !matches!(record.storage, GeneralMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let round = Generation::next(record.last_maintenance).ok_or(Error::Exhausted)?;
        Ok(CareId {
            cell: self.id,
            round,
        })
    }

    fn install_round(self, held: &mut TurnAccess<'_>, maintenance: Care) {
        let state = held.access(&self.slot.0).expect("original Cell");
        let record = state
            .ordinary_mut()
            .and_then(|slot| slot.record_mut())
            .expect("preflighted ordinary Cell");
        record.last_maintenance = Some(maintenance.id.round);
        record.admission = Admission::Maintaining(maintenance);
    }

    pub(in crate::basis) fn check_maintenance_control(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        current: ControlRef,
    ) -> Result<(), Error> {
        self.maintained(held, id)?.check_control(current)
    }

    pub(in crate::basis) fn takeover_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        current: ControlRef,
        successor: ControlRef,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        state.check_control(current)?;
        if state.accesses.exception.current().is_some() {
            return Err(Error::Access);
        }
        state.care.current = successor;
        Ok(())
    }

    fn maintained<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        id: CareId,
    ) -> Result<Maintained<'a>, Error> {
        if self.id != id.cell {
            return Err(Error::Scope);
        }
        self.slot.maintained(held, id)
    }

    pub(in crate::basis) fn quiescence_observation(
        self,
        held: &mut TurnAccess<'_>,
        round: CareId,
        after: Option<UseId>,
    ) -> Result<CareObservation, Error> {
        self.maintained(held, round)?;
        Ok(CareObservation {
            slot: self.slot,
            round,
            after,
        })
    }

    pub(in crate::basis) fn maintenance_phase(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
    ) -> Result<CarePhase, Error> {
        Ok(self.maintained(held, id)?.phase())
    }

    /// A pass to the end of the original slots does not establish drain.
    /// Only the actual AccessStore becoming empty closes this phase.
    pub(in crate::basis) fn advance_drain(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
    ) -> Result<CarePhase, Error> {
        let state = self.maintained(held, id)?;
        if matches!(state.phase(), CarePhase::Draining { .. }) && state.accesses.is_empty() {
            state.care.progress = RoundProgress::Synchronizing { after: None };
        }
        Ok(state.phase())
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
        id: CareId,
        after: Option<UseId>,
    ) -> Result<CarePhase, Error> {
        let state = self.maintained(held, id)?;
        if !state.accesses.is_empty() {
            return Err(Error::Access);
        }
        match state.phase() {
            CarePhase::Synchronizing { after: original } if original == after => {
                state.care.progress = RoundProgress::Quiescent { after };
                Ok(CarePhase::Quiescent { after })
            }
            CarePhase::Quiescent { after: original } if original == after => {
                Ok(CarePhase::Quiescent { after })
            }
            _ => Err(Error::Access),
        }
    }

    /// Observe the local round under the original Cell Turn. The logical
    /// owner must match it to its own request before committing an exit.
    pub(in crate::basis) fn current_maintenance(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<Option<(CareId, CarePhase)>, Error> {
        let state = held.access(&self.slot.0).expect("original Cell");
        if state.generation != Some(self.id.generation) {
            return Err(Error::Scope);
        }
        let slot = state.ordinary()?;
        match slot.record()?.admission {
            Admission::Maintaining(maintenance) => {
                Ok(Some((maintenance.id, phase(&maintenance, &slot.accesses))))
            }
            Admission::Open | Admission::Shut => Ok(None),
        }
    }

    pub(in crate::basis) fn check_maintenance_exit(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        after: Option<UseId>,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        if state.phase() != (CarePhase::Quiescent { after })
            || !state.accesses.is_empty()
            || !matches!(state.material, GeneralMaterial::Retained(_))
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
        id: CareId,
        after: Option<UseId>,
        exit: CareExit,
    ) -> Result<(), Error> {
        self.check_maintenance_exit(held, id, after)?;
        // This exit replaces the gate itself, not just its active Care.
        let state = held.access(&self.slot.0).expect("original Cell");
        let record = state
            .ordinary_mut()
            .and_then(|slot| slot.record_mut())
            .expect("preflighted physical exit");
        record.admission = match exit {
            CareExit::Open => Admission::Open,
            CareExit::Shut => Admission::Shut,
        };
        Ok(())
    }

    pub(in crate::basis::cell) fn check_conversion(
        self,
        held: &mut TurnAccess<'_>,
        source: ConversionSource,
    ) -> Result<(), Error> {
        self.check_maintenance_control(held, source.round, source.control)?;
        self.check_maintenance_exit(held, source.round, source.after)
    }

    pub(in crate::basis::cell) fn finish_conversion(
        self,
        held: &mut TurnAccess<'_>,
        source: ConversionSource,
    ) {
        self.finish_maintenance_exit(held, source.round, source.after, CareExit::Shut)
            .expect("preflighted conversion boundary remains protected");
    }
}
