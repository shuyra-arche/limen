//! A trusted CPU byte request through the Cell's retained RAM relationship.
use super::*;
use crate::basis::pend::{
    BranchRevoker, DirectSlot, HOLDING_TURNS, HoldingAccess, MAX_DEPTH, Registration, UseTarget,
};
use limen_treaty::model::ByteLength;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Read,
    Write(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Read(u8),
    Written,
    Cancelled,
}

/// A control permit for one resident consumer. The original physical issuer
/// independently selects that same consumer, range and rights.
#[derive(Clone, Copy)]
pub struct Permit(usize);

struct Pending {
    access: AcceptedAccess,
    registration: Registration,
    source: &'static CellConstruction,
    range: ByteRange,
    extent: PhysicalRange,
    rights: Rights,
    operation: Option<Operation>,
}

enum Request {
    Empty,
    Pending(Pending),
    Done(AccessId, Outcome),
}
enum Step {
    Finished(Outcome),
    Pending(&'static CellSlot, &'static CellConstruction, Registration),
}

struct State {
    shut: bool,
    request: Request,
}

/// One prepaid request and its result, retained independently of the caller.
pub struct ByteRequest(TurnLock<State>);

impl AccessRequest {
    pub fn for_direct_bytes(owner: &'static ByteRequest, rights: Rights) -> Self {
        Self {
            rights,
            audience: Some(Audience::Direct(ptr::from_ref(owner).addr())),
        }
    }
}

impl ByteRequest {
    pub const fn new() -> Self {
        Self(TurnLock::new(State {
            shut: false,
            request: Request::Empty,
        }))
    }

    /// # Safety
    /// The caller controls this resident trusted consumer and authorizes the
    /// receiver to submit operations for independently supplied Cell grants.
    pub unsafe fn issue(
        &'static self,
        receiver: &'static DirectSlot<Permit>,
        mode: TurnMode,
    ) -> Result<(HoldingAccess<Permit>, BranchRevoker), Error> {
        let mut ws = TurnWorkspace::<3>::new();
        let mut plan = ws.plan();
        plan.insert(&self.0).expect("consumer");
        receiver.plan_publication(&mut plan);
        plan.acquire(mode, |held| {
            if held.access(&self.0).expect("consumer").shut {
                return Err(Error::Shut);
            }
            Ok(receiver.publish(held, Permit(ptr::from_ref(self).addr()))?)
        })?
    }

    pub fn submit(
        &'static self,
        preparation: &'static AccessPreparation,
        id: AccessId,
        authority: HoldingAccess<Permit>,
        op: Operation,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let input = preparation.discover(id)?;
        let region = input.region();
        let required = match op {
            Operation::Read => Rights::READ,
            Operation::Write(_) => Rights::WRITE,
        };
        if region.bytes.length() != ByteLength::new(1)
            || !input.rights().covers(required)
            || !Rights::READ_WRITE.covers(input.rights())
        {
            return Err(Error::Access);
        }
        let mut ws = TurnWorkspace::<{ 4 + HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        input.plan(&mut plan);
        plan.insert(&self.0).expect("byte request");
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            let state = held.access(&self.0).expect("byte request");
            if state.shut {
                return Err(Error::Shut);
            }
            if !matches!(state.request, Request::Empty) {
                return Err(Error::Occupied);
            }
            let permit = authority.resolve(held)?;
            if permit.0 != ptr::from_ref(self).addr() {
                return Err(Error::Scope);
            }
            let state = held.access(&input.slot().0).expect("Cell");
            if state.accesses.ordinary()?.active != 1 {
                return Err(Error::Occupied);
            }
            let record = state.cell.as_ref().ok_or(Error::Scope)?;
            let Storage::Retained(storage) = &record.storage else {
                return Err(Error::Access);
            };
            if !storage
                .bytes_in(region.bytes)
                .is_some_and(|bytes| bytes.is_bare_range(input.physical()))
            {
                return Err(Error::Scope);
            }
            let target = Self::target(id);
            let use_edge = authority.prepare_use(held, target.0)?;
            let access = input.accept(held, target, Audience::Direct(permit.0))?;
            let registration = use_edge.publish(held);
            held.access(&input.slot().0)
                .expect("Cell")
                .accesses
                .ordinary()
                .expect("ordinary access")
                .direct = true;
            held.access(&self.0).expect("byte request").request = Request::Pending(Pending {
                access,
                registration,
                source: input.source(),
                range: region.bytes,
                extent: input.physical(),
                rights: input.rights(),
                operation: Some(op),
            });
            Ok(())
        })?
    }

    fn target(id: AccessId) -> AccessConsumer {
        let key = id.0;
        let cell = key.scope();
        AccessConsumer(UseTarget::new::<Self>(
            cell.slot,
            cell.generation,
            key.slot(),
            key.generation(),
        ))
    }

    pub fn shut(&self) -> Result<(), Error> {
        Ok(self.0.acquire(|s| s.shut = true)?)
    }

    /// The one-byte native effect and its receipt share the final Turn. An
    /// interrupted observer retries by identity; completed writes never replay.
    pub fn advance(&self, id: AccessId, mode: TurnMode) -> Result<Outcome, Error> {
        let info = self.0.acquire(|s| match &s.request {
            Request::Done(current, result) if *current == id => Ok(Step::Finished(*result)),
            Request::Pending(p) if p.access.id() == id => {
                Ok(Step::Pending(p.access.slot(), p.source, p.registration))
            }
            _ => Err(Error::Scope),
        })??;
        let (slot, source, registration) = match info {
            Step::Pending(slot, source, edge) => (slot, source, edge),
            Step::Finished(result) => return Ok(result),
        };
        let mut ws = TurnWorkspace::<{ 3 + MAX_DEPTH }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.0).expect("consumer");
        slot.plan(&mut plan);
        plan.insert(&source.0).expect("physical issuer");
        if let Err(error) = registration.plan_admission(&mut plan) {
            return self.0.acquire(|state| match state.request {
                Request::Done(current, result) if current == id => Ok(result),
                _ => Err(Error::Pend(error)),
            })?;
        }
        plan.acquire(mode, |held| {
            match &held.access(&self.0).expect("consumer").request {
                Request::Done(current, result) if *current == id => return Ok(*result),
                Request::Pending(p) if p.access.id() == id && p.registration == registration => {}
                _ => return Err(Error::Scope),
            }
            let live = match registration.check_admission(held) {
                Ok(()) => true,
                Err(pend::Error::Revoked) => false,
                Err(e) => return Err(Error::Pend(e)),
            };
            let source_open = !CellConstruction::original(
                held.access(&source.0).expect("physical issuer"),
                id.0.scope(),
            )?
            .holding
            .is_shut();
            let (s, mut cell) = slot.together(held, &self.0);
            let Request::Pending(p) = &s.request else {
                return Err(Error::Scope);
            };
            let run = live && source_open && !s.shut && p.access.admission_open(&cell)?;
            let storage = &cell.state.cell.as_ref().ok_or(Error::Scope)?.storage;
            let Storage::Retained(storage) = storage else {
                return Err(Error::Access);
            };
            let bytes = storage.bytes_in(p.range).ok_or(Error::Scope)?;
            if run && p.operation.is_some() && !bytes.is_bare_range(p.extent) {
                return Err(Error::Scope);
            }
            // This registration reserves the complete original Cell against
            // other hardware/software uses. The constructor initialized RAM.
            p.access
                .finish_locked(&mut cell, Self::target(id), p.extent, p.rights, None)?;
            let result = match p.operation.filter(|_| run) {
                Some(Operation::Read) => Outcome::Read(unsafe { bytes.read_byte() }),
                Some(Operation::Write(byte)) => {
                    unsafe { bytes.write_byte(byte) };
                    Outcome::Written
                }
                None => Outcome::Cancelled,
            };
            s.request = Request::Done(id, result);
            registration
                .unregister(held)
                .expect("validated original registration");
            Ok(result)
        })?
    }

    /// Drive the original control branch after the submitting holding exits.
    pub fn advance_revocation(&self, sweep: &pend::Sweep, mode: TurnMode) -> Result<bool, Error> {
        match sweep.discover(mode)? {
            pend::Discovery::Settled => Ok(true),
            pend::Discovery::Progress | pend::Discovery::Scanned => Ok(false),
            pend::Discovery::Use(edge) => {
                let id = self.0.acquire(|state| match &state.request {
                    Request::Pending(p) if p.registration == edge => Some(p.access.id()),
                    _ => None,
                })?;
                if let Some(id) = id {
                    self.advance(id, mode)?;
                } else {
                    let mut workspace = TurnWorkspace::<1>::new();
                    let mut plan = workspace.plan();
                    edge.plan_branch(&mut plan);
                    if plan.acquire(mode, |held| edge.check_handoff(held))?? {
                        return Err(Error::Scope);
                    }
                }
                Ok(false)
            }
        }
    }

    pub fn accept_closed_access(
        &self,
        cursor: &mut AccessCursor,
        consumer: AccessConsumer,
        id: AccessId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if consumer != Self::target(id) {
            return Err(Error::Scope);
        }
        let slot = cursor.slot();
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        slot.plan(&mut plan);
        plan.insert(&self.0).expect("consumer");
        plan.acquire(mode, |held| {
            let (state, mut cell) = slot.together(held, &self.0);
            if cursor.check_consumer(&mut cell, consumer, id)? {
                let Request::Pending(p) = &mut state.request else {
                    return Err(Error::Scope);
                };
                if p.access.id() != id || !ptr::eq(p.access.slot(), slot) {
                    return Err(Error::Scope);
                }
                p.operation = None;
            }
            cursor.acknowledge(&mut cell, id);
            Ok(())
        })?
    }

    pub fn forget(&self, id: AccessId) -> Result<(), Error> {
        self.0.acquire(|s| {
            if !matches!(s.request, Request::Done(current, _) if current == id) {
                return Err(Error::Scope);
            }
            s.request = Request::Empty;
            Ok(())
        })?
    }
}

impl Default for ByteRequest {
    fn default() -> Self {
        Self::new()
    }
}
