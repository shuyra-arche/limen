//! Resident request and result storage for Ordinary Holding operations.

use core::{fmt, ptr};

use limen_treaty::model::PageOffset;

use crate::{
    basis::{
        cell::{CellId, CellOrigin, CellPublicationId, CellReturn},
        pend::HoldingLocator,
    },
    metal::{
        identity::treaty::Generation,
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
    },
};

use super::super::{Error, FlatId, FlatPermit, HeldAt};

/// The original operation and authority identities, without operable grants.
/// A preparation only reserves the receiver. The operation still has to
/// verify live authority and exact inputs with all affected owners protected.
#[derive(Clone, Copy)]
pub enum HoldingOperation {
    Hold {
        target: FlatId,
        at: PageOffset,
        hold: HoldingLocator<FlatPermit>,
        construction: &'static CellOrigin,
        cell: CellId,
    },
    HoldPrivate {
        target: FlatId,
        at: PageOffset,
        hold: HoldingLocator<FlatPermit>,
        cell: CellId,
    },
    HoldShared {
        target: FlatId,
        at: PageOffset,
        hold: HoldingLocator<FlatPermit>,
        publication: CellPublicationId,
        cell: CellId,
    },
    Transfer {
        source: HeldAt,
        transfer: HoldingLocator<FlatPermit>,
        target: FlatId,
        at: PageOffset,
        hold: HoldingLocator<FlatPermit>,
    },
    Release {
        source: HeldAt,
        release: HoldingLocator<FlatPermit>,
        receiver: &'static CellReturn,
    },
}

impl PartialEq for HoldingOperation {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (
                Self::Hold {
                    target,
                    at,
                    hold,
                    construction,
                    cell,
                },
                Self::Hold {
                    target: target_other,
                    at: at_other,
                    hold: hold_other,
                    construction: construction_other,
                    cell: cell_other,
                },
            ) => {
                target == target_other
                    && at == at_other
                    && hold == hold_other
                    && ptr::eq(construction, construction_other)
                    && cell == cell_other
            }
            (
                Self::HoldPrivate {
                    target,
                    at,
                    hold,
                    cell,
                },
                Self::HoldPrivate {
                    target: target_other,
                    at: at_other,
                    hold: hold_other,
                    cell: cell_other,
                },
            ) => {
                target == target_other
                    && at == at_other
                    && hold == hold_other
                    && cell == cell_other
            }
            (
                Self::HoldShared {
                    target,
                    at,
                    hold,
                    publication,
                    cell,
                },
                Self::HoldShared {
                    target: target_other,
                    at: at_other,
                    hold: hold_other,
                    publication: publication_other,
                    cell: cell_other,
                },
            ) => {
                target == target_other
                    && at == at_other
                    && hold == hold_other
                    && publication == publication_other
                    && cell == cell_other
            }
            (
                Self::Transfer {
                    source,
                    transfer,
                    target,
                    at,
                    hold,
                },
                Self::Transfer {
                    source: source_other,
                    transfer: transfer_other,
                    target: target_other,
                    at: at_other,
                    hold: hold_other,
                },
            ) => {
                source == source_other
                    && transfer == transfer_other
                    && target == target_other
                    && at == at_other
                    && hold == hold_other
            }
            (
                Self::Release {
                    source,
                    release,
                    receiver,
                },
                Self::Release {
                    source: source_other,
                    release: release_other,
                    receiver: receiver_other,
                },
            ) => {
                source == source_other
                    && release == release_other
                    && ptr::eq(receiver, receiver_other)
            }
            _ => false,
        }
    }
}

impl Eq for HoldingOperation {}

/// A release result confirms disposition handoff to the original CellReturn.
/// The downstream source refund is a separate operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HoldingResult {
    Held(HeldAt),
    Transferred(HeldAt),
    Released { held: HeldAt, cell: CellId },
}

impl HoldingOperation {
    fn matches(self, result: HoldingResult) -> bool {
        match (self, result) {
            (Self::Hold { target, at, .. }, HoldingResult::Held(held))
            | (Self::HoldPrivate { target, at, .. }, HoldingResult::Held(held))
            | (Self::HoldShared { target, at, .. }, HoldingResult::Held(held))
            | (Self::Transfer { target, at, .. }, HoldingResult::Transferred(held)) => {
                held.flat == target && held.start == at
            }
            (Self::Release { source, .. }, HoldingResult::Released { held, .. }) => source == held,
            _ => false,
        }
    }
}

struct Slot {
    generation: Option<Generation>,
    state: State,
    observers: usize,
}

#[derive(Clone, Copy)]
enum State {
    Empty,
    Pending(HoldingOperation),
    Done(HoldingOperation, HoldingResult),
}

/// Prepaid resident position for one request or its unacknowledged result.
pub struct HoldingRequest(TurnLock<Slot>);

impl HoldingRequest {
    pub const fn new() -> Self {
        Self(TurnLock::new(Slot {
            generation: None,
            state: State::Empty,
            observers: 0,
        }))
    }

    /// Reserve a fresh request before any Holding or Cell effect. The owner
    /// keeps its exact ticket when invoking the business operation.
    pub fn prepare(
        &'static self,
        input: HoldingOperation,
        mode: TurnMode,
    ) -> Result<HoldingRequestId, Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.0).expect("holding request position");
        plan.acquire(mode, |held| {
            let slot = held.access(&self.0).expect("holding request position");
            if !matches!(slot.state, State::Empty) || slot.observers != 0 {
                return Err(Error::Conflict);
            }
            let generation = Generation::next(slot.generation).ok_or(Error::Exhausted)?;
            slot.generation = Some(generation);
            slot.state = State::Pending(input);
            Ok(HoldingRequestId {
                request: self,
                generation,
            })
        })?
    }
}

impl Default for HoldingRequest {
    fn default() -> Self {
        Self::new()
    }
}

/// Exact stable request position and non-reusing generation.
#[derive(Clone, Copy)]
pub struct HoldingRequestId {
    request: &'static HoldingRequest,
    generation: Generation,
}

impl PartialEq for HoldingRequestId {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.request, other.request) && self.generation == other.generation
    }
}

impl Eq for HoldingRequestId {}

impl fmt::Debug for HoldingRequestId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("HoldingRequestId")
            .field("request", &ptr::from_ref(self.request))
            .field("generation", &self.generation)
            .finish()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HoldingReceipt {
    request: HoldingRequestId,
    pub result: HoldingResult,
}

impl HoldingRequestId {
    pub(crate) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.request.0)
            .expect("original holding request");
    }

    fn original(self, slot: &mut Slot) -> Result<&mut State, Error> {
        if slot.generation != Some(self.generation) || matches!(slot.state, State::Empty) {
            return Err(Error::Gone);
        }
        Ok(&mut slot.state)
    }

    fn check_input(
        self,
        slot: &mut Slot,
        input: HoldingOperation,
    ) -> Result<Option<HoldingResult>, Error> {
        match *self.original(slot)? {
            State::Pending(original) if original == input => Ok(None),
            State::Done(original, result) if original == input => Ok(Some(result)),
            _ => Err(Error::Scope),
        }
    }

    /// A replay may be read before looking up either former Flat or Cell.
    pub(super) fn replay(self, input: HoldingOperation) -> Result<Option<HoldingResult>, Error> {
        self.request
            .0
            .acquire(|slot| self.check_input(slot, input))?
    }

    /// The joint operation must validate the exact still-pending request
    /// again even if the same request was read before discovery.
    pub(super) fn check(
        self,
        held: &mut TurnAccess<'_>,
        input: HoldingOperation,
    ) -> Result<Option<HoldingResult>, Error> {
        self.check_input(held.access(&self.request.0).ok_or(Error::Scope)?, input)
    }

    /// Publish only after the exact input and result position were checked
    /// under this same joint protection. No fallible edge follows the effect.
    pub(super) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        input: HoldingOperation,
        result: HoldingResult,
    ) {
        let slot = held
            .access(&self.request.0)
            .expect("original holding request");
        let state = self
            .original(slot)
            .expect("validated holding request generation");
        assert!(matches!(*state, State::Pending(original) if original == input));
        assert!(input.matches(result));
        *state = State::Done(input, result);
    }

    /// Reacquire the exact result independently of any original Flat, Cell,
    /// authority, dispatcher, or return response. None means still pending.
    pub fn receipt(self) -> Result<Option<HoldingReceipt>, Error> {
        self.request.0.acquire(|slot| self.receipt_at(slot))?
    }

    fn receipt_at(self, slot: &mut Slot) -> Result<Option<HoldingReceipt>, Error> {
        Ok(match *self.original(slot)? {
            State::Done(_, result) => Some(HoldingReceipt {
                request: self,
                result,
            }),
            _ => None,
        })
    }

    pub(crate) fn observed(self, held: &mut TurnAccess<'_>) -> Result<bool, Error> {
        let slot = held
            .access(&self.request.0)
            .expect("original holding request");
        self.receipt_at(slot).map(|receipt| receipt.is_some())
    }

    pub(crate) fn retain_observation(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let slot = held
            .access(&self.request.0)
            .expect("original holding request");
        self.original(slot)?;
        slot.observers = slot.observers.checked_add(1).ok_or(Error::Capacity)?;
        Ok(())
    }

    pub(crate) fn release_observation(self, held: &mut TurnAccess<'_>) {
        let slot = held
            .access(&self.request.0)
            .expect("original holding request");
        assert_eq!(slot.generation, Some(self.generation));
        slot.observers = slot.observers.checked_sub(1).expect("original observation");
    }

    /// Abandon the exact request if its business operation has not committed.
    pub fn cancel(self) -> Result<(), Error> {
        self.request.0.acquire(|slot| {
            let state = self.original(slot)?;
            if !matches!(state, State::Pending(_)) {
                return Err(Error::Conflict);
            }
            *state = State::Empty;
            Ok(())
        })?
    }

    /// Acknowledging the exact terminal receipt permits receiver reuse.
    pub fn acknowledge(self, receipt: HoldingReceipt) -> Result<(), Error> {
        self.request.0.acquire(|slot| {
            let observed = slot.observers != 0;
            let state = self.original(slot)?;
            if self != receipt.request
                || !matches!(*state, State::Done(_, result) if result == receipt.result)
            {
                return Err(Error::Scope);
            }
            if observed {
                return Err(Error::Conflict);
            }
            *state = State::Empty;
            Ok(())
        })?
    }
}
