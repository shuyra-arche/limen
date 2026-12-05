//! A trusted CPU byte request through the Cell's retained RAM relationship.
use super::{
    AcceptedAccess, AccessConsumer, AccessCursor, AccessId, AccessPreparation, AccessRequest,
    Admission, ByteRange, CellOrigin, CellPermit, CellSlot, Error, OrdinaryMaterial, PhysicalRange,
    PreparationSource, Rights, TurnLock, TurnMode, TurnWorkspace, pend, ptr,
};
use crate::basis::pend::{
    BranchRevoker, CHAIN_TURNS, DirectSlot, HOLDING_TURNS, HoldingAccess, Registration, UseTarget,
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

// Private preparations retain their original construction source.
// Both shared admission paths retain the same exact physical Pend registration.
#[derive(Clone, Copy)]
enum Source {
    Prepared(&'static CellOrigin),
    Registered(Registration),
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        match (*self, *other) {
            (Self::Prepared(a), Self::Prepared(b)) => ptr::eq(a, b),
            (Self::Registered(a), Self::Registered(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Source {}

struct Pending {
    access: AcceptedAccess,
    registration: Registration,
    physical: Source,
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
    Pending(&'static CellSlot, Source, Registration),
}

struct State {
    shut: bool,
    request: Request,
}

/// One prepaid request and its result, retained independently of the caller.
pub struct ByteRequest(TurnLock<State>);

impl AccessRequest {
    pub fn for_direct_bytes(owner: &'static ByteRequest, rights: Rights) -> Self {
        Self::for_direct(owner, rights)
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

    /// Accept a separately published physical preparation at its original
    /// source. A shared preparation registers the exact physical Pend use
    /// together with the consumer control before any byte effect.
    pub fn submit_prepared(
        &'static self,
        preparation: &'static AccessPreparation,
        id: AccessId,
        authority: HoldingAccess<Permit>,
        op: Operation,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let input = preparation.discover_direct(id)?;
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
        let mut ws = TurnWorkspace::<{ 3 + 2 * HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        input.plan_direct(&mut plan)?;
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
            let record = state.ordinary()?.record()?;
            let OrdinaryMaterial::Retained(storage) = &record.storage else {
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
            let physical_use = match input.source() {
                PreparationSource::Origin(_) => None,
                PreparationSource::Holding(source) => Some(source.prepare_use(held, target.0)?),
            };
            let access = input.accept_direct(held, target, self)?;
            let registration = use_edge.publish(held);
            let physical = match input.source() {
                PreparationSource::Origin(source) => Source::Prepared(source),
                PreparationSource::Holding(_) => Source::Registered(
                    physical_use.expect("preflighted physical use").publish(held),
                ),
            };
            held.access(&self.0).expect("byte request").request = Request::Pending(Pending {
                access,
                registration,
                physical,
                range: region.bytes,
                extent: input.physical(),
                rights: input.rights(),
                operation: Some(op),
            });
            Ok(())
        })?
    }

    /// Jointly accept the exact physical authorization and the original
    /// consumer control. A direct byte operation needs no independently
    /// published preparation; both durable registrations precede its effect.
    pub fn submit(
        &'static self,
        physical: HoldingAccess<CellPermit>,
        range: ByteRange,
        authority: HoldingAccess<Permit>,
        op: Operation,
        mode: TurnMode,
    ) -> Result<AccessId, Error> {
        let required = match op {
            Operation::Read => Rights::READ,
            Operation::Write(_) => Rights::WRITE,
        };
        if range.length() != ByteLength::new(1) {
            return Err(Error::Access);
        }
        let request = AccessRequest::for_direct_bytes(self, required);
        let mut discovery = TurnWorkspace::<HOLDING_TURNS>::new();
        let mut plan = discovery.plan();
        physical.plan(&mut plan)?;
        let cell = plan.acquire(mode, |held| {
            physical.resolve(held).map(|permit| permit.cell)
        })??;

        let mut ws = TurnWorkspace::<{ 2 + 2 * HOLDING_TURNS }>::new();
        let mut plan = ws.plan();
        physical.plan(&mut plan)?;
        authority.plan(&mut plan)?;
        cell.slot().plan(&mut plan);
        plan.insert(&self.0).expect("byte request");
        plan.acquire(mode, |held| {
            let state = held.access(&self.0).expect("byte request");
            if state.shut {
                return Err(Error::Shut);
            }
            if !matches!(state.request, Request::Empty) {
                return Err(Error::Occupied);
            }
            let control = authority.resolve(held)?;
            if control.0 != ptr::from_ref(self).addr() {
                return Err(Error::Scope);
            }
            let permit = physical.resolve(held)?;
            if permit.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            permit.narrow(range, request)?;
            let audience = request.audience.expect("direct byte audience");
            cell.check_open(held)?;
            let extent = cell
                .physical()
                .start()
                .advance(ByteLength::new(range.start().get()))
                .and_then(|start| start.range(range.length()))
                .ok_or(Error::Scope)?;
            let id = {
                let mut locked = cell.slot().locked(held);
                let slot = cell.state(&mut locked)?.ordinary_mut()?;
                let record = slot.record()?;
                if record.admission != Admission::Open {
                    return Err(Error::Shut);
                }
                let OrdinaryMaterial::Retained(storage) = &record.storage else {
                    return Err(Error::Access);
                };
                if !storage
                    .bytes_in(range)
                    .is_some_and(|bytes| bytes.is_bare_range(extent))
                {
                    return Err(Error::Scope);
                }
                slot.accesses.direct_position(cell.id())?
            };
            let target = Self::target(id);
            let control_use = authority.prepare_use(held, target.0)?;
            let physical_use = physical.prepare_use(held, target.0)?;

            let access = {
                let mut locked = cell.slot().locked(held);
                cell.state(&mut locked)
                    .expect("preflighted Cell")
                    .ordinary_mut()
                    .expect("preflighted ordinary Cell")
                    .accesses
                    .publish_direct(id, range, required, target)
            };
            let access = AcceptedAccess::direct(cell.slot(), access, audience);
            let registration = control_use.publish(held);
            let physical = physical_use.publish(held);
            held.access(&self.0).expect("byte request").request = Request::Pending(Pending {
                access,
                registration,
                physical: Source::Registered(physical),
                range,
                extent,
                rights: required,
                operation: Some(op),
            });
            Ok(id)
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
                Ok(Step::Pending(p.access.slot(), p.physical, p.registration))
            }
            _ => Err(Error::Scope),
        })??;
        let (slot, physical, registration) = match info {
            Step::Pending(slot, physical, edge) => (slot, physical, edge),
            Step::Finished(result) => return Ok(result),
        };
        let mut ws = TurnWorkspace::<{ 3 + 2 * CHAIN_TURNS }>::new();
        let mut plan = ws.plan();
        plan.insert(&self.0).expect("consumer");
        slot.plan(&mut plan);
        if let Source::Prepared(source) = physical {
            plan.insert(&source.0).expect("original physical source");
        }
        let planned = registration
            .plan_admission(&mut plan)
            .and_then(|()| match physical {
                Source::Prepared(_) => Ok(()),
                Source::Registered(edge) => edge.plan_admission(&mut plan),
            });
        if let Err(error) = planned {
            return self.0.acquire(|state| match state.request {
                Request::Done(current, result) if current == id => Ok(result),
                _ => Err(Error::Pend(error)),
            })?;
        }
        plan.acquire(mode, |held| {
            match &held.access(&self.0).expect("consumer").request {
                Request::Done(current, result) if *current == id => return Ok(*result),
                Request::Pending(p)
                    if p.access.id() == id
                        && p.registration == registration
                        && p.physical == physical => {}
                _ => return Err(Error::Scope),
            }
            let live = match registration.check_admission(held) {
                Ok(()) => true,
                Err(pend::Error::Revoked) => false,
                Err(e) => return Err(Error::Pend(e)),
            };
            let source_open = match physical {
                Source::Prepared(source) => !CellOrigin::original(
                    held.access(&source.0).expect("original physical source"),
                    id.0.scope(),
                )?
                .holding
                .is_shut(),
                Source::Registered(edge) => match edge.check_admission(held) {
                    Ok(()) => true,
                    Err(pend::Error::Revoked) => false,
                    Err(e) => return Err(Error::Pend(e)),
                },
            };
            let (s, mut cell) = slot.together(held, &self.0);
            let Request::Pending(p) = &s.request else {
                return Err(Error::Scope);
            };
            let run = live && source_open && !s.shut && p.access.admission_open(&cell)?;
            let storage = &cell.state.ordinary()?.record()?.storage;
            let OrdinaryMaterial::Retained(storage) = storage else {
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
            if let Source::Registered(edge) = physical {
                edge.unregister(held)
                    .expect("validated physical registration");
            }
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
                    Request::Pending(p)
                        if p.registration == edge || p.physical == Source::Registered(edge) =>
                    {
                        Some(p.access.id())
                    }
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
