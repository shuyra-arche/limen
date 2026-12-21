//! Resident request and result storage for Ordinary Slot operations.

use core::ptr;

use limen_treaty::model::PageOffset;

use crate::{
    basis::{
        cell::CellId,
        material::{CellPublicationId, CellReturn},
        pend::{HoldingAccess, HoldingIdentity, Observe},
    },
    utils::{
        identity::treaty::Use,
        sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
    },
};

use super::{
    Error, FlatId, FlatPermit, HeldAt,
    result::{Prepaid, Request, RequestId},
};

/// Hold and Transfer bind a target coordinate to its newly issued Slot.
/// Release binds its original Slot to the returned Cell. Only identities
/// survive here. A caller must present its actual holdings for admission.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Operation<D, R> {
    grant: HoldingIdentity,
    change: Change<D, R>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Change<D, R> {
    Hold {
        target: D,
        cell: CellId,
        publication: Option<CellPublicationId>,
    },
    Transfer {
        source: HeldAt,
        transfer: HoldingIdentity,
        target: D,
    },
    Release {
        source: HeldAt,
        receiver: usize,
        cell: R,
    },
}

/// Preparing an operation reserves only its result position.
pub type SlotOperation = Operation<(FlatId, PageOffset), ()>;
type Completed = Operation<HeldAt, CellId>;

impl SlotOperation {
    pub fn hold_private(
        target: FlatId,
        at: PageOffset,
        hold: HoldingAccess<FlatPermit, Observe>,
        cell: CellId,
    ) -> Self {
        Self {
            grant: hold.identity(),
            change: Change::Hold {
                target: (target, at),
                cell,
                publication: None,
            },
        }
    }

    pub fn hold_shared(
        target: FlatId,
        at: PageOffset,
        hold: HoldingAccess<FlatPermit, Observe>,
        publication: CellPublicationId,
        cell: CellId,
    ) -> Self {
        Self {
            grant: hold.identity(),
            change: Change::Hold {
                target: (target, at),
                cell,
                publication: Some(publication),
            },
        }
    }

    pub fn transfer(
        source: HeldAt,
        transfer: HoldingAccess<FlatPermit, Observe>,
        target: FlatId,
        at: PageOffset,
        hold: HoldingAccess<FlatPermit, Observe>,
    ) -> Self {
        Self {
            grant: hold.identity(),
            change: Change::Transfer {
                source,
                transfer: transfer.identity(),
                target: (target, at),
            },
        }
    }

    pub fn release(
        source: HeldAt,
        release: HoldingAccess<FlatPermit, Observe>,
        receiver: &'static CellReturn,
    ) -> Self {
        Self {
            grant: release.identity(),
            // Equality only. The joint Turn checks the actual static receiver.
            change: Change::Release {
                source,
                receiver: ptr::from_ref(receiver).addr(),
                cell: (),
            },
        }
    }
}

/// A release result confirms disposition handoff to the original CellReturn.
/// The downstream source refund is a separate operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SlotResult {
    Held(HeldAt),
    Transferred(HeldAt),
    Released { held: HeldAt, cell: CellId },
}

impl SlotResult {
    // Both fresh execution and replay have matched the original operation.
    pub(super) fn placement(self) -> HeldAt {
        match self {
            Self::Held(at) | Self::Transferred(at) => at,
            Self::Released { .. } => unreachable!("release cannot match a placement"),
        }
    }
}

impl<D, R> Operation<D, R> {
    fn map<T, C>(
        self,
        place: impl FnOnce(D) -> T,
        returned: impl FnOnce(R) -> C,
    ) -> Operation<T, C> {
        let change = match self.change {
            Change::Hold {
                target,
                cell,
                publication,
            } => Change::Hold {
                target: place(target),
                cell,
                publication,
            },
            Change::Transfer {
                source,
                transfer,
                target,
            } => Change::Transfer {
                source,
                transfer,
                target: place(target),
            },
            Change::Release {
                source,
                receiver,
                cell,
            } => Change::Release {
                source,
                receiver,
                cell: returned(cell),
            },
        };
        Operation {
            grant: self.grant,
            change,
        }
    }
}

impl Completed {
    fn input(self) -> SlotOperation {
        self.map(|held| (held.flat(), held.start), |_| ())
    }

    fn result(self) -> SlotResult {
        match self.change {
            Change::Hold { target, .. } => SlotResult::Held(target),
            Change::Transfer { target, .. } => SlotResult::Transferred(target),
            Change::Release { source, cell, .. } => SlotResult::Released { held: source, cell },
        }
    }
}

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
            ticket.position(held).publish(ticket.generation(), input);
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
        match slot.read(self.generation()).ok_or(Error::Gone)? {
            Use::Pending(original) if *original == input => Ok(None),
            Use::Ready(done) if done.input() == input => Ok(Some(done.result())),
            _ => Err(Error::Scope),
        }
    }

    /// A replay may be read before looking up either former Flat or Cell.
    pub(super) fn attempt(
        self,
        input: SlotOperation,
        operation: impl FnOnce() -> Result<SlotResult, Error>,
    ) -> Result<SlotResult, Error> {
        super::result::replay_attempt(
            || {
                self.storage()
                    .state
                    .acquire(|slot| self.check_input(slot, input))?
            },
            operation,
        )
    }

    /// The joint operation must validate the exact still-pending request
    /// again even if the same request was read before discovery.
    pub(super) fn check(
        self,
        held: &mut TurnAccess<'_>,
        input: SlotOperation,
    ) -> Result<Option<SlotResult>, Error> {
        self.check_input(
            held.access(&self.storage().state).ok_or(Error::Scope)?,
            input,
        )
    }

    /// Publish only after the exact input and result position were checked
    /// under this same joint protection. No fallible edge follows the effect.
    pub(super) fn finish(
        self,
        held: &mut TurnAccess<'_>,
        input: SlotOperation,
        result: SlotResult,
    ) -> SlotResult {
        let slot = self.position(held);
        assert!(
            matches!(slot.read(self.generation()), Some(Use::Pending(original)) if *original == input)
        );
        let done = input.map(
            |_| match result {
                SlotResult::Held(target) | SlotResult::Transferred(target) => target,
                _ => unreachable!("placement produced a target"),
            },
            |()| match result {
                SlotResult::Released { cell, .. } => cell,
                _ => unreachable!("release produced a Cell"),
            },
        );
        assert!(done.input() == input);
        assert_eq!(done.result(), result);
        slot.resolve(self.generation(), done);
        result
    }

    /// Reacquire the exact result independently of any original Flat, Cell,
    /// authority, dispatcher, or return response. None means still pending.
    pub fn receipt(self) -> Result<Option<SlotReceipt>, Error> {
        self.storage().state.acquire(|slot| {
            Ok(match slot.read(self.generation()).ok_or(Error::Gone)? {
                Use::Ready(done) => Some(SlotReceipt {
                    request: self,
                    result: done.result(),
                }),
                Use::Pending(_) => None,
            })
        })?
    }

    /// Abandon the exact request if its business operation has not committed.
    pub fn cancel(self) -> Result<(), Error> {
        self.storage().state.acquire(|slot| {
            if !matches!(
                slot.read(self.generation()).ok_or(Error::Gone)?,
                Use::Pending(_)
            ) {
                return Err(Error::Conflict);
            }
            slot.cancel(self.generation());
            Ok(())
        })?
    }

    /// Acknowledging the exact terminal receipt permits receiver reuse.
    pub fn acknowledge(self, receipt: SlotReceipt) -> Result<(), Error> {
        self.storage().state.acquire(|slot| {
            let original = slot.read(self.generation()).ok_or(Error::Gone)?;
            if self != receipt.request
                || !matches!(original, Use::Ready(done) if done.result() == receipt.result)
            {
                return Err(Error::Scope);
            }
            slot.acknowledge(self.generation())
        })?
    }
}
