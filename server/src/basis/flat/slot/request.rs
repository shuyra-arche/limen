//! Resident request and result storage for Ordinary Slot operations.

use core::ptr;

use limen_treaty::model::PageOffset;

use crate::{
    basis::{
        cell::{CellId, CellPublicationId, CellReturn},
        pend::{HoldingAccess, Observe},
    },
    utils::{
        identity::treaty::Use,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

use super::super::{
    Error, FlatId, FlatPermit, HeldAt,
    result::{Prepaid, Request, RequestId},
};

/// The original operation and authority identities, without operable grants.
/// A preparation only reserves the receiver. The operation still has to
/// verify live authority and exact inputs with all affected owners protected.
#[derive(Clone, Copy)]
pub enum SlotOperation {
    HoldPrivate {
        target: FlatId,
        at: PageOffset,
        hold: HoldingAccess<FlatPermit, Observe>,
        cell: CellId,
    },
    HoldShared {
        target: FlatId,
        at: PageOffset,
        hold: HoldingAccess<FlatPermit, Observe>,
        publication: CellPublicationId,
        cell: CellId,
    },
    Transfer {
        source: HeldAt,
        transfer: HoldingAccess<FlatPermit, Observe>,
        target: FlatId,
        at: PageOffset,
        hold: HoldingAccess<FlatPermit, Observe>,
    },
    Release {
        source: HeldAt,
        release: HoldingAccess<FlatPermit, Observe>,
        receiver: &'static CellReturn,
    },
}

impl PartialEq for SlotOperation {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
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
                target == target_other && at == at_other && hold == hold_other && cell == cell_other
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

impl Eq for SlotOperation {}

/// A release result confirms disposition handoff to the original CellReturn.
/// The downstream source refund is a separate operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlotResult {
    Held(HeldAt),
    Transferred(HeldAt),
    Released { held: HeldAt, cell: CellId },
}

impl SlotOperation {
    fn matches(self, result: SlotResult) -> bool {
        match (self, result) {
            (Self::HoldPrivate { target, at, .. }, SlotResult::Held(held))
            | (Self::HoldShared { target, at, .. }, SlotResult::Held(held))
            | (Self::Transfer { target, at, .. }, SlotResult::Transferred(held)) => {
                held.flat() == target && held.start == at
            }
            (Self::Release { source, .. }, SlotResult::Released { held, .. }) => source == held,
            _ => false,
        }
    }
}

// Preserve the original operand for replay, even if the Flat and Cell
// have already returned. Neither the operand nor its result owns a grant.
type Completed = (SlotOperation, SlotResult);

/// Prepaid resident position for one request or its unacknowledged result.
pub type SlotRequest = Request<SlotOperation, Completed>;
pub type SlotRequestId = RequestId<SlotOperation, Completed>;

impl SlotRequest {
    /// Reserve a fresh request before any Slot or Cell effect. The owner
    /// keeps its exact ticket when invoking the business operation.
    pub fn prepare(
        &'static self,
        input: SlotOperation,
        mode: TurnMode,
    ) -> Result<SlotRequestId, Error> {
        let mut workspace = TurnWorkspace::<1>::new();
        let mut plan = workspace.plan();
        self.plan(&mut plan);
        plan.acquire(mode, |held| {
            let ticket = self.preflight(held)?;
            ticket.position(held).publish(ticket.generation, input);
            Ok(ticket)
        })?
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlotReceipt {
    request: SlotRequestId,
    pub result: SlotResult,
}

impl SlotRequestId {
    fn check_input(
        self,
        slot: &Prepaid<SlotOperation, Completed>,
        input: SlotOperation,
    ) -> Result<Option<SlotResult>, Error> {
        match slot.read(self.generation).ok_or(Error::Gone)? {
            Use::Pending(original) if *original == input => Ok(None),
            Use::Ready((original, result)) if *original == input => Ok(Some(*result)),
            _ => Err(Error::Scope),
        }
    }

    /// A replay may be read before looking up either former Flat or Cell.
    pub(super) fn replay(self, input: SlotOperation) -> Result<Option<SlotResult>, Error> {
        self.request
            .0
            .acquire(|slot| self.check_input(slot, input))?
    }

    /// The joint operation must validate the exact still-pending request
    /// again even if the same request was read before discovery.
    pub(super) fn check(
        self,
        held: &mut TurnAccess<'_>,
        input: SlotOperation,
    ) -> Result<Option<SlotResult>, Error> {
        self.check_input(held.access(&self.request.0).ok_or(Error::Scope)?, input)
    }

    /// Publish only after the exact input and result position were checked
    /// under this same joint protection. No fallible edge follows the effect.
    pub(super) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        input: SlotOperation,
        result: SlotResult,
    ) {
        let slot = self.position(held);
        assert!(
            matches!(slot.read(self.generation), Some(Use::Pending(original)) if *original == input)
        );
        assert!(input.matches(result));
        slot.resolve(self.generation, (input, result));
    }

    /// Reacquire the exact result independently of any original Flat, Cell,
    /// authority, dispatcher, or return response. None means still pending.
    pub fn receipt(self) -> Result<Option<SlotReceipt>, Error> {
        self.request.0.acquire(|slot| {
            Ok(match slot.read(self.generation).ok_or(Error::Gone)? {
                Use::Ready((_, result)) => Some(SlotReceipt {
                    request: self,
                    result: *result,
                }),
                Use::Pending(_) => None,
            })
        })?
    }

    /// Abandon the exact request if its business operation has not committed.
    pub fn cancel(self) -> Result<(), Error> {
        self.request.0.acquire(|slot| {
            if !matches!(
                slot.read(self.generation).ok_or(Error::Gone)?,
                Use::Pending(_)
            ) {
                return Err(Error::Conflict);
            }
            slot.cancel(self.generation);
            Ok(())
        })?
    }

    /// Acknowledging the exact terminal receipt permits receiver reuse.
    pub fn acknowledge(self, receipt: SlotReceipt) -> Result<(), Error> {
        self.request.0.acquire(|slot| {
            let original = slot.read(self.generation).ok_or(Error::Gone)?;
            if self != receipt.request
                || !matches!(original, Use::Ready((_, result)) if *result == receipt.result)
            {
                return Err(Error::Scope);
            }
            slot.acknowledge(self.generation)
        })?
    }
}
