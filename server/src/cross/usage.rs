//! One local, exclusive PCI source with a retained coherent DMA aperture.
use crate::basis::{
    cell::{
        AdoptedUse, Error, Rights, UseConsumer, UseCursor, UseId, UseReceiver,
        direct::{Control, ControlOwner, Permit, PublishedControl},
    },
    pend,
};
use crate::utils::{
    identity::treaty::Use,
    sync::treaty::{TurnMode, TurnWorkspace},
};
use core::cell::{Ref, RefCell, RefMut};
use core::ptr;
use metal::memory::access::treaty::command::{CommandControl, Direction};
use metal::model::ExternalRange;
use metal::model::PhysicalRange;
use {
    crate::basis::{
        cage::{Directory, ObjectSlot},
        pend::{HOLDING_PINS, HOLDING_TURNS, HoldingAccess, RegisteredUse},
    },
    metal::pci::EcamBusMaster,
};

/// An original bus window retained by the actual platform controller.
#[derive(Clone, Copy)]
pub struct CoherentWindow {
    physical: PhysicalRange,
    bus: ExternalRange,
}
impl CoherentWindow {
    /// # Safety
    /// The platform owns this exact inbound PCI path to coherent ordinary
    /// RAM, its attributes and full address width. Retain it unchanged for
    /// the controller's lifetime. Exclude interception and competing agents.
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Pending,
    /// The trusted source accepted the command; its DMA and fabric have
    /// drained, and the original Bus Master Enable is confirmed clear.
    Drained,
    /// Submission acknowledgement was lost. The original source has drained
    /// and stopped, but its data effect cannot be reported as a success.
    DrainedUncertain,
}

struct Active {
    access: AdoptedUse,
    extent: PhysicalRange,
    rights: Rights,
    grant: RegisteredUse,
    confirmed: bool,
}

// The access remains pending until the device and its fabric have drained.
type Position = crate::utils::identity::treaty::Outcome<Active, (UseId, Outcome)>;

struct Controller {
    function: EcamBusMaster<'static>,
    driver: &'static mut dyn CommandControl,
    path: CoherentWindow,
    position: Position,
    order: fn(),
}

/// A prepaid, processor-local command owner. Its original platform owner
/// retains this position independently of every request and control holding.
pub struct Command {
    native: RefCell<Option<Controller>>,
    control: Control,
}

impl Command {
    /// Select this exact qualified source as the physical access audience.
    pub fn access_request(&'static self, rights: Rights) -> crate::basis::cell::UseRequest {
        crate::basis::cell::UseRequest::for_direct(self, rights)
    }

    /// # Safety
    /// Supply the exact same exclusively owned, initially idle function,
    /// trusted driver and coherent inbound bus aperture. The driver issues
    /// only the selected command and proves completion of every fabric effect.
    /// Preserve the register/clock/reset and successor service while any
    /// request is live. The order primitive synchronizes CPU and DMA access.
    pub unsafe fn admit(
        mut function: EcamBusMaster<'static>,
        driver: &'static mut dyn CommandControl,
        path: CoherentWindow,
        order: fn(),
    ) -> Result<
        Self,
        (
            EcamBusMaster<'static>,
            &'static mut dyn CommandControl,
            Error,
        ),
    > {
        if function.enabled() != Ok(false) || !driver.drained() {
            return Err((function, driver, Error::Occupied));
        }
        Ok(Self {
            native: RefCell::new(Some(Controller {
                function,
                driver,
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

    fn controller(&self) -> Result<Ref<'_, Controller>, Error> {
        let slot = self.native.try_borrow().map_err(|_| Error::Occupied)?;
        Ref::filter_map(slot, Option::as_ref).map_err(|_| Error::Shut)
    }

    fn controller_mut(&self) -> Result<RefMut<'_, Controller>, Error> {
        let slot = self.native.try_borrow_mut().map_err(|_| Error::Occupied)?;
        RefMut::filter_map(slot, Option::as_mut).map_err(|_| Error::Shut)
    }

    /// Read back the original function's bus-master command bit.
    pub fn bus_master_enabled(&self) -> Result<bool, Error> {
        self.controller_mut()?
            .function
            .enabled()
            .map_err(|_| Error::Access)
    }

    fn target(id: UseId) -> UseConsumer {
        id.consumer::<Self>()
    }

    pub fn original(&self) -> Result<Option<UseId>, Error> {
        Ok(self
            .controller()?
            .position
            .use_result()
            .map(|entry| match entry {
                Use::Pending(work) => work.access.id(),
                Use::Ready((id, _)) => *id,
            }))
    }

    /// Hardware is first enabled only after both authorities and the original
    /// Cell are committed to the recoverable request. A failed native write
    /// leaves the request active for the independent drain worker.
    pub fn submit(
        &'static self,
        receiver: &'static UseReceiver,
        id: UseId,
        authority: HoldingAccess<Permit>,
        direction: Direction,
        mode: TurnMode,
    ) -> Result<Outcome, Error> {
        let mut state = self.controller_mut()?;
        if self.control.is_shut()? {
            return Err(Error::Shut);
        }
        if !matches!(state.position, Position::Vacant) {
            return Err(Error::Occupied);
        }
        let input = receiver.discover_access(id)?;
        let extent = input.physical();
        let addr = state.path.locate(extent)?;
        let required = match direction {
            Direction::ReadMemory => Rights::READ,
            Direction::WriteMemory => Rights::WRITE,
        };
        let rights = input.rights();
        if !rights.covers(required)
            || !Rights::READ_WRITE.covers(rights)
            || !state
                .driver
                .supports(addr.start().get(), addr.length().get(), direction)
        {
            return Err(Error::Access);
        }
        if state.function.enabled().map_err(|_| Error::Access)? || !state.driver.drained() {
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
            let target = Self::target(id);
            let registration = authority.prepare_use(held, target.0)?;
            let access = input.accept_direct(held, target, self, &registration)?;
            state.position = Position::Pending(Active {
                access,
                extent,
                rights,
                grant: registration.publish(held),
                confirmed: false,
            });
            Ok::<_, Error>(())
        })??;
        // This source remains exclusively borrowed across the claim and issue.
        // A later revoke discovers Active and must wait for its original drain.
        (state.order)();
        if unsafe { state.function.enable() }.is_ok() {
            let confirmed = unsafe {
                state
                    .driver
                    .submit(addr.start().get(), addr.length().get(), direction)
            };
            let Position::Pending(work) = &mut state.position else {
                unreachable!()
            };
            work.confirmed = confirmed;
        }
        Ok(Outcome::Pending)
    }

    pub fn advance(&self, id: UseId, mode: TurnMode) -> Result<Outcome, Error> {
        let mut state = self.controller_mut()?;
        match &state.position {
            Position::Ready((original, outcome)) if *original == id => return Ok(*outcome),
            Position::Pending(work) if work.access.id() == id => (),
            _ => return Err(Error::Scope),
        }
        if !state.driver.drained() {
            return Ok(Outcome::Pending);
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
            if !grant.registered(held)? || !physical.registered(held)? {
                return Err(Error::Scope);
            }
            let mut cell = slot.locked(held);
            work.access.finish_locked(
                &mut cell,
                Self::target(id),
                work.extent,
                work.rights,
                None,
            )?;
            grant
                .unregister(held)
                .expect("original DMA control registration");
            physical
                .unregister(held)
                .expect("original DMA physical registration");
            Ok::<_, Error>(())
        })??;
        let outcome = if work.confirmed {
            Outcome::Drained
        } else {
            Outcome::DrainedUncertain
        };
        state.position.resolve((id, outcome));
        Ok(outcome)
    }

    /// Either original branch may outlive the submitter. A revoke
    /// prevents new submissions. A command already issued retains its full
    /// physical use until the independent device owner confirms drain.
    pub fn advance_revocation(&self, sweep: &pend::Sweep, mode: TurnMode) -> Result<bool, Error> {
        match sweep.discover(mode)? {
            pend::Discovery::Settled => Ok(true),
            pend::Discovery::Progress | pend::Discovery::Scanned => Ok(false),
            pend::Discovery::Use(edge) => {
                let id = match &self.controller()?.position {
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
    /// drain owner. The accepted Use remains live until advance.
    pub fn accept_closed_access(
        &self,
        cursor: &mut UseCursor,
        consumer: UseConsumer,
        id: UseId,
        mode: TurnMode,
    ) -> Result<(), Error> {
        if consumer != Self::target(id) {
            return Err(Error::Scope);
        }
        let state = self.controller()?;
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

/// Independent local ownership of the native controls and result position.
/// The designated successor retains this holder through original detachment.
#[must_use]
pub struct Owner {
    original: &'static Command,
}

impl Owner {
    /// The physical issuer may select this consumer without acquiring
    /// authority to issue permits, close the endpoint, or take its controls.
    pub fn consumer(&self) -> &'static Command {
        self.original
    }

    /// Return the original native controls after closure and acknowledgement
    /// of the last result. This consumer identity remains permanently closed.
    pub fn detach(
        &self,
    ) -> Result<(EcamBusMaster<'static>, &'static mut dyn CommandControl), Error> {
        let mut slot = self
            .original
            .native
            .try_borrow_mut()
            .map_err(|_| Error::Occupied)?;
        let state = slot.as_mut().ok_or(Error::Shut)?;
        if !self.original.control.is_shut()?
            || !matches!(state.position, Position::Vacant)
            || !state.driver.drained()
            || state.function.enabled().map_err(|_| Error::Access)?
        {
            return Err(Error::Occupied);
        }
        let original = slot.take().expect("original controller");
        Ok((original.function, original.driver))
    }

    /// Publish the sole submission control. Native device custody never
    /// crosses processors or enters the shared Cage object.
    pub fn publish_in(
        &self,
        directory: Directory<'_>,
        slot: &'static ObjectSlot<ControlOwner>,
        mode: TurnMode,
    ) -> Result<PublishedControl, Error> {
        let _native = self.original.controller()?;
        self.original.control.publish_in(directory, slot, mode)
    }

    pub fn shut(&self) -> Result<(), Error> {
        let _native = self.original.controller_mut()?;
        self.original.control.shut()
    }

    pub fn forget(&self, id: UseId) -> Result<(), Error> {
        let mut state = self.original.controller_mut()?;
        if !matches!(state.position, Position::Ready((original, _)) if original == id) {
            return Err(Error::Scope);
        }
        assert!(state.position.forget(|_| None));
        Ok(())
    }
}
