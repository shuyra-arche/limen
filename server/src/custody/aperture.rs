//! One local, exclusive PCI source with a retained coherent DMA aperture.
use crate::basis::{
    material::{
        Error, Rights,
        direct::{Control, ControlOwner, Permit, PublishedControl},
        grip,
    },
    pend,
};
use crate::utils::{
    identity::treaty::Use,
    sync::treaty::{TurnMode, TurnWorkspace},
};
use core::cell::{Ref, RefCell, RefMut};
use core::ptr;
use metal::memory::access::treaty::Drain;
use metal::model::ExternalRange;
use metal::model::PhysicalRange;
use {
    crate::basis::{
        cage::{Directory, ObjectSlot},
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RegisteredUse},
    },
    metal::pci::EcamBusMaster,
};

/// An original bus window retained by the actual platform source.
#[derive(Clone, Copy)]
pub struct CoherentWindow {
    physical: PhysicalRange,
    bus: ExternalRange,
}
impl CoherentWindow {
    /// # Safety
    /// The platform owns this exact inbound PCI path to coherent ordinary
    /// RAM, its attributes and full address width. Retain it unchanged for
    /// the source's lifetime. Exclude interception and competing agents.
    pub unsafe fn admit(physical: PhysicalRange, bus: ExternalRange) -> Result<Self, Error> {
        if physical.length() != bus.length() || physical.length().get() == 0 {
            return Err(Error::Scope);
        }
        Ok(Self { physical, bus })
    }

    pub fn locate(&self, physical: PhysicalRange) -> Result<ExternalRange, Error> {
        if !self.physical.covers(physical) {
            return Err(Error::Scope);
        }
        self.bus
            .start()
            .advance(
                physical
                    .start()
                    .distance(self.physical.start())
                    .ok_or(Error::Scope)?,
            )
            .and_then(|base| base.range(physical.length()))
            .ok_or(Error::Scope)
    }
}

/// Only the lifetime of the exposure is observable here. No device result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Progress {
    Pending,
    Drained,
}

struct Active {
    access: grip::Access,
    grant: RegisteredUse,
}

// The access remains pending until the device and its fabric have drained.
type Position = crate::utils::identity::treaty::Outcome<Active, grip::Id>;

struct Source {
    function: EcamBusMaster<'static>,
    drain: &'static mut dyn Drain,
    path: CoherentWindow,
    position: Position,
    order: fn(),
}

/// A prepaid, processor-local source owner. Its original platform owner
/// retains this position independently of every request and control holding.
pub struct Aperture {
    native: RefCell<Option<Source>>,
    control: Control,
}

impl Aperture {
    /// Select this exact qualified source as the physical access audience.
    pub fn access_request(&'static self, rights: Rights) -> grip::Spec {
        grip::Spec::for_direct(self, rights)
    }

    /// # Safety
    /// Supply the exact same exclusively owned, initially idle function,
    /// independent drain and coherent inbound bus aperture. Exclude all other
    /// issuers and uncontrolled traffic, including autonomous device access.
    /// Preserve the register/clock/reset and successor service while any
    /// request is live. The order primitive synchronizes CPU and DMA access.
    pub unsafe fn admit(
        mut function: EcamBusMaster<'static>,
        drain: &'static mut dyn Drain,
        path: CoherentWindow,
        order: fn(),
    ) -> Result<Self, (EcamBusMaster<'static>, &'static mut dyn Drain, Error)> {
        if function.enabled() != Ok(false) || !drain.drained() {
            return Err((function, drain, Error::Occupied));
        }
        Ok(Self {
            native: RefCell::new(Some(Source {
                function,
                drain,
                path,
                position: Position::Vacant,
                order,
            })),
            control: Control::new(),
        })
    }

    /// Bind the unique original platform holder to this permanent position.
    pub fn owner(&'static mut self) -> Owner {
        Owner { original: self }
    }

    fn source(&self) -> Result<Ref<'_, Source>, Error> {
        let slot = self.native.try_borrow().map_err(|_| Error::Occupied)?;
        Ref::filter_map(slot, Option::as_ref).map_err(|_| Error::Shut)
    }

    fn source_mut(&self) -> Result<RefMut<'_, Source>, Error> {
        let slot = self.native.try_borrow_mut().map_err(|_| Error::Occupied)?;
        RefMut::filter_map(slot, Option::as_mut).map_err(|_| Error::Shut)
    }

    /// Read back the original function's bus-master command bit.
    pub fn bus_master_enabled(&self) -> Result<bool, Error> {
        self.source_mut()?
            .function
            .enabled()
            .map_err(|_| Error::Access)
    }

    pub fn original(&self) -> Result<Option<grip::Id>, Error> {
        Ok(self
            .source()?
            .position
            .use_result()
            .map(|entry| match entry {
                Use::Pending(work) => work.access.id(),
                Use::Ready(id) => *id,
            }))
    }

    /// Consume the physical access and control together before opening the
    /// source. Err leaves the request untouched. Ok(None) means enable was
    /// uncertain. Both Ok cases require independent retirement via advance.
    ///
    /// # Safety
    /// The trusted issuer must confine all effects to this exact range and
    /// permission. Preflight must not issue. Do not expose an unrestricted
    /// doorbell on an untranslated bus. The closures are bounded, cannot
    /// unwind and cannot retain register access beyond the drain contract.
    pub unsafe fn with_access<R>(
        &'static self,
        receiver: &'static grip::Palm,
        id: grip::Id,
        authority: HoldingAccess<Permit>,
        required: Rights,
        mode: TurnMode,
        check: impl FnOnce(&dyn Drain, ExternalRange) -> bool,
        open: impl FnOnce(&mut dyn Drain, ExternalRange) -> R,
    ) -> Result<Option<R>, Error> {
        let mut state = self.source_mut()?;
        if self.control.is_shut()? {
            return Err(Error::Shut);
        }
        if !matches!(state.position, Position::Vacant) {
            return Err(Error::Occupied);
        }
        let input = receiver.discover_access(id)?;
        let extent = input.physical();
        let addr = state.path.locate(extent)?;
        let rights = input.rights();
        if !matches!(required, Rights::READ | Rights::WRITE | Rights::READ_WRITE)
            || !rights.covers(required)
            || !Rights::READ_WRITE.covers(rights)
            || !check(state.drain, addr)
        {
            return Err(Error::Access);
        }
        if state.function.enabled().map_err(|_| Error::Access)? || !state.drain.drained() {
            return Err(Error::Occupied);
        }
        let mut ws = TurnWorkspace::<{ 3 + 2 * HOLDING_TURNS }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = ws.plan_with_pins(&mut pins);
        input.plan_access(&mut plan)?;
        authority.plan(&mut plan)?;
        self.control.plan(&mut plan);
        plan.acquire(mode, |held| {
            if !self.control.open_held(held) {
                return Err(Error::Shut);
            }
            if !authority.resolve(held)?.admits(&self.control) {
                return Err(Error::Scope);
            }
            let control = authority.prepare_use(held, id.consumer::<Self>())?;
            let (access, grant) = input.accept_direct(held, self, control)?;
            state.position = Position::Pending(Active { access, grant });
            Ok::<_, Error>(())
        })??;
        (state.order)();
        if unsafe { state.function.enable() }.is_err() {
            return Ok(None);
        }
        Ok(Some(open(state.drain, addr)))
    }

    pub fn advance(&self, id: grip::Id, mode: TurnMode) -> Result<Progress, Error> {
        let mut state = self.source_mut()?;
        match &state.position {
            Position::Ready(original) if *original == id => return Ok(Progress::Drained),
            Position::Pending(work) if work.access.id() == id => (),
            _ => return Err(Error::Scope),
        }
        if !state.drain.drained() {
            return Ok(Progress::Pending);
        }
        state.function.stop().map_err(|_| Error::Access)?;
        (state.order)();
        let Position::Pending(work) = &state.position else {
            unreachable!()
        };
        let slot = work.access.slot();
        let mut ws = TurnWorkspace::<5>::new();
        let mut pins = [const { None }; 2];
        let mut plan = ws.plan_with_pins(&mut pins);
        let grant = work.grant.locator();
        grant.plan_retirement(&mut plan)?;
        let physical = work.access.registration();
        physical.plan_retirement(&mut plan)?;
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let consumer = id.consumer::<Self>();
            if grant.retirement_target(held)? != Some(consumer)
                || physical.retirement_target(held)? != Some(consumer)
            {
                return Err(Error::Scope);
            }
            let cell = slot.locked(held);
            let work = state.position.pending().expect("checked physical access");
            // The original device and fabric are quiescent. No address
            // translation or renewed permission is needed for this return.
            work.access.exclusive::<Self>(&cell)?;
            let pending = state
                .position
                .take_pending()
                .expect("checked physical access");
            pending.access.finish(held);
            pending.grant.release(held);
            state.position = Position::Ready(id);
            Ok::<_, Error>(())
        })??;
        Ok(Progress::Drained)
    }

    /// Either original branch may outlive the submitter. A revoke
    /// prevents new submissions. A command already issued retains its full
    /// physical use until the independent device owner confirms drain.
    pub fn advance_revocation(&self, sweep: &pend::Sweep, mode: TurnMode) -> Result<bool, Error> {
        match sweep.discover(mode)? {
            pend::Discovery::Settled => Ok(true),
            pend::Discovery::Progress | pend::Discovery::Scanned => Ok(false),
            pend::Discovery::Use(edge) => {
                let id = match &self.source()?.position {
                    Position::Pending(work)
                        if work.grant.locator() == edge || work.access.registration() == edge =>
                    {
                        Some(work.access.id())
                    }
                    _ => None,
                };
                if let Some(id) = id {
                    self.advance(id, mode)?;
                } else {
                    let mut space = TurnWorkspace::<1>::new();
                    let mut pins = [const { None }; 1];
                    let mut plan = space.plan_with_pins(&mut pins);
                    edge.plan_branch(&mut plan)?;
                    if plan.acquire(mode, |held| edge.check_handoff(held))?? {
                        return Err(Error::Scope);
                    }
                }
                Ok(false)
            }
        }
    }

    /// A closing Cell can hand the exact issued command to its original
    /// drain owner. The consumer holds the Grip until advance.
    pub fn accept_closed_access(
        &self,
        cursor: &mut grip::Scan,
        consumer: grip::Consumer,
        id: grip::Id,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if consumer != id.consumer::<Self>() {
            return Err(Error::Scope);
        }
        let state = self.source()?;
        let slot = cursor.slot();
        let mut ws = TurnWorkspace::<1>::new();
        let mut plan = ws.plan();
        slot.plan(&mut plan);
        plan.acquire(mode, |held| {
            let mut cell = slot.locked(held);
            if cursor.check_consumer(&mut cell, consumer, id)?
                && !matches!(&state.position, Position::Pending(work) if work.access.id() == id && ptr::eq(work.access.slot(),slot)) {
                return Err(Error::Scope);
            }
            cursor.acknowledge(&mut cell, id);
            Ok(())
        })?
    }
}

/// Independent local ownership of the native controls and return position.
/// The designated successor retains this holder through original detachment.
#[must_use]
pub struct Owner {
    original: &'static Aperture,
}

impl Owner {
    /// The physical issuer may select this consumer without acquiring
    /// authority to issue permits, close the endpoint, or take its controls.
    pub fn consumer(&self) -> &'static Aperture {
        self.original
    }

    /// Return the original native controls after closure and acknowledgement
    /// of the last return. This consumer identity remains permanently closed.
    pub fn detach(&self) -> Result<(EcamBusMaster<'static>, &'static mut dyn Drain), Error> {
        let mut slot = self
            .original
            .native
            .try_borrow_mut()
            .map_err(|_| Error::Occupied)?;
        let state = slot.as_mut().ok_or(Error::Shut)?;
        if !self.original.control.is_shut()?
            || !matches!(state.position, Position::Vacant)
            || !state.drain.drained()
            || state.function.enabled().map_err(|_| Error::Access)?
        {
            return Err(Error::Occupied);
        }
        let original = slot.take().expect("original source");
        Ok((original.function, original.drain))
    }

    /// Publish the sole submission control. Native device custody never
    /// crosses processors or enters the shared Cage object.
    pub fn publish_in(
        &self,
        directory: Directory<'_>,
        slot: &'static ObjectSlot<ControlOwner>,
        mode: TurnMode,
    ) -> Result<PublishedControl, Error> {
        let _native = self.original.source()?;
        self.original.control.publish_in(directory, slot, mode)
    }

    pub fn shut(&self) -> Result<(), Error> {
        let _native = self.original.source_mut()?;
        self.original.control.shut()
    }

    pub fn forget(&self, id: grip::Id) -> Result<(), Error> {
        let mut state = self.original.source_mut()?;
        if !matches!(state.position, Position::Ready(original) if original == id) {
            return Err(Error::Scope);
        }
        assert!(state.position.forget(|_| None));
        Ok(())
    }
}
