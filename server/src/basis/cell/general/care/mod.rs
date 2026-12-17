//! Temporary general admission closure of the exact held physical instance.

use super::usage::GeneralUses;
use crate::basis::cell::{
    Admission, CellId, CellLocator, CellStorage, Error, GeneralMaterial, Generation, Key,
    TurnAccess, UseId, conversion::ConversionSource,
};

pub(in crate::basis) mod usage;

use crate::basis::pend::HoldingIdentity;

/// Never reused within a Cell instance. A later Holding or maintenance
/// round cannot consume an earlier drain or synchronization decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CareId {
    pub(in crate::basis::cell) cell: CellId,
    pub(super) round: Generation,
}

impl CareId {
    // The round already identifies the Cell. An access in its history
    // still needs its exact local position and generation.
    pub(in crate::basis) fn position(self, access: UseId) -> Option<Key<()>> {
        (access.cell() == self.cell).then_some(access.0.local())
    }

    pub(in crate::basis) fn access(self, position: Key<()>) -> UseId {
        UseId(position.in_scope(self.cell))
    }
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

/// Between exceptions only the initial boundary must be distinguished
/// from a settled access. Exactly one access can advance the position and
/// then hides the old boundary until it settles in this same round.
#[derive(Clone, Copy, Eq, PartialEq)]
enum RoundProgress {
    Draining { next: usize },
    Synchronizing { after_access: bool },
    Quiescent { after_access: bool },
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis::cell) struct Care {
    mode: CareMode,
    progress: RoundProgress,
    current: HoldingIdentity,
}

/// The original, validated round and the only local facts used by Care.
struct Maintained<'a> {
    cell: CellId,
    care: &'a mut Care,
    material: &'a mut GeneralMaterial,
    uses: &'a mut GeneralUses,
}

fn phase(cell: CellId, care: &Care, uses: &GeneralUses) -> CarePhase {
    let last = || uses.last_exception(cell);
    if uses.exception.state.is_some() {
        return CarePhase::Accessing { access: last() };
    }
    match care.progress {
        RoundProgress::Draining { next } => CarePhase::Draining { next },
        RoundProgress::Synchronizing { after_access } => CarePhase::Synchronizing {
            after: after_access.then(last),
        },
        RoundProgress::Quiescent { after_access } => CarePhase::Quiescent {
            after: after_access.then(last),
        },
    }
}

impl Maintained<'_> {
    fn phase(&self) -> CarePhase {
        phase(self.cell, self.care, self.uses)
    }

    fn check_control(&self, current: HoldingIdentity) -> Result<(), Error> {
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
        if !id.cell.names_storage(self) || state.generation != Some(id.cell.generation) {
            return Err(Error::Scope);
        }
        let slot = state.general_mut()?;
        let record = slot.record.as_mut().ok_or(Error::Scope)?;
        if record.admission.generation != Some(id.round) {
            return Err(Error::Scope);
        }
        match &mut record.admission.state {
            Admission::Maintaining(care) => Ok(Maintained {
                cell: id.cell,
                care,
                material: &mut record.storage,
                uses: &mut slot.uses,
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

    pub(super) fn initial(current: HoldingIdentity) -> Self {
        Self {
            mode: CareMode::ReadWrite,
            progress: RoundProgress::Quiescent {
                after_access: false,
            },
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
    /// Freeze general admission after the logical owner has preflighted
    /// its original request and receiving position in this Turn.
    pub(in crate::basis) fn begin_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        mode: CareMode,
        current: HoldingIdentity,
    ) -> Result<CareId, Error> {
        self.check_open(held)?;
        let state = held.access(&self.slot.0).expect("original Cell");
        let slot = state.general_mut()?;
        slot.uses.next_exception()?;
        let record = slot.record_mut()?;
        if !matches!(record.storage, GeneralMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let round = record.admission.next_generation().ok_or(Error::Exhausted)?;
        record.admission.advance(
            round,
            Admission::Maintaining(Care {
                mode,
                progress: RoundProgress::Draining { next: 0 },
                current,
            }),
        );
        Ok(CareId {
            cell: self.id(),
            round,
        })
    }

    pub(in crate::basis) fn check_maintenance_control(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        current: HoldingIdentity,
    ) -> Result<(), Error> {
        self.maintained(held, id)?.check_control(current)
    }

    /// Flat consumes the original successor's consent under this same
    /// Turn. Only this transition can change the controller of a live round.
    pub(in crate::basis) fn takeover_maintenance(
        self,
        held: &mut TurnAccess<'_>,
        id: CareId,
        successor: HoldingIdentity,
    ) -> Result<(), Error> {
        let state = self.maintained(held, id)?;
        if state.care.current == successor {
            return Err(Error::Scope);
        }
        if state.uses.exception.state.is_some() {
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
        if self.id() != id.cell {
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
        if matches!(state.phase(), CarePhase::Draining { .. }) && state.uses.is_empty() {
            state.care.progress = RoundProgress::Synchronizing {
                after_access: false,
            };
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
        if !state.uses.is_empty() {
            return Err(Error::Access);
        }
        match state.phase() {
            CarePhase::Synchronizing { after: original } if original == after => {
                state.care.progress = RoundProgress::Quiescent {
                    after_access: after.is_some(),
                };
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
        if state.generation != Some(self.generation) {
            return Err(Error::Scope);
        }
        let slot = state.general()?;
        let gate = &slot.record()?.admission;
        match &gate.state {
            Admission::Maintaining(maintenance) => {
                let round = gate.generation.expect("active maintenance round");
                Ok(Some((
                    CareId {
                        cell: self.id(),
                        round,
                    },
                    phase(self.id(), maintenance, &slot.uses),
                )))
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
            || !state.uses.is_empty()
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
            .general_mut()
            .and_then(|slot| slot.record_mut())
            .expect("preflighted physical exit");
        record.admission.state = match exit {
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
