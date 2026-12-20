//! Ordinary construction after the first handoff. Only the dispatcher
//! withdraws the private tree, after the actual User has left its stack.
use crate::{
    basis::{
        cage::{CageOwner, CageStorage, CloseProgress, ObjectProgress, ObjectSlot},
        pend::{
            BranchRevoker, HoldingAccess, HoldingSlot, PendPool, RecordCursor, RecordDiscovery,
            RootSupply,
        },
        unit::{End, PublishedUnit, UnitCustody, UnitId, UnitPermit, UnitRights},
    },
    cross::{
        continuation::{Current, UnitPool},
        founding::create_user_local,
    },
    entry::{boot::KernelRoot, hook},
    utils::sync::treaty::TurnMode::Fast,
};
use metal::processor::treaty::user::Image;

pub struct Destination {
    cage: CageStorage,
    controller: CageStorage,
    position: ObjectSlot<UnitCustody>,
    stop: HoldingSlot<UnitPermit>,
}
impl Destination {
    pub const fn new() -> Self {
        Self {
            cage: CageStorage::new(),
            controller: CageStorage::new(),
            position: ObjectSlot::new(),
            stop: HoldingSlot::new(),
        }
    }
    /// Bind one original attempt before switching. The supplier can resume
    /// even after a Unit exists but its publication or STOP grant was refused.
    pub fn prepare(&'static self, root: &'static mut KernelRoot, image: Image) -> Loading {
        Loading {
            root: Some(root),
            image,
            destination: self,
            cage: None,
            controller: None,
            unit: None,
            object: None,
            local: Local::Paused,
            cancelling: None,
            units: None,
        }
    }
}
impl Default for Destination {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
pub enum Error {
    Cage(crate::basis::cage::Error),
    Nest(crate::basis::mapping::Error),
    Pend(crate::basis::pend::Error),
    Unit(crate::basis::unit::Error),
    Permit(crate::basis::unit::PermitError),
    Creation(crate::cross::founding::Error),
    Ending(crate::cross::continuation::ending::Error),
    State,
}

#[derive(Clone, Copy)]
enum Local {
    Paused,
    Resuming,
    Pausing,
}
#[derive(Clone, Copy)]
enum Cancel {
    Switch,
    Stop,
    End,
    Reap,
    Revoke,
    Detach,
    Take,
    Slot,
    Cage,
    Closing,
    Controller,
    Final,
    Return,
}

#[must_use]
pub struct Loading {
    destination: &'static Destination,
    image: Image,
    root: Option<&'static mut KernelRoot>,
    cage: Option<CageOwner>,
    controller: Option<CageOwner>,
    unit: Option<UnitId>,
    units: Option<&'static UnitPool>,
    object: Option<PublishedUnit>,
    local: Local,
    cancelling: Option<Cancel>,
}

impl Loading {
    /// # Safety
    /// Run exclusively on the original processor. Keep both paths, the
    /// immutable program and its actual backing through every retry.
    #[inline(never)]
    pub unsafe fn load(
        &mut self,
        current: &mut Current,
        records: &'static PendPool<UnitPermit>,
    ) -> Result<Loaded, Error> {
        let processor = current.occupancy().map_err(|_| Error::State)?.processor();
        unsafe { self.load_on(current.units, processor, records) }
    }

    /// Before Seal the original processor may found a dormant Unit. A normal
    /// Loader instead supplies the processor of its actual occupancy.
    /// # Safety
    /// Same private root and backing contract as [Self::load].
    #[inline(never)]
    pub(super) unsafe fn load_on(
        &mut self,
        units: &'static UnitPool,
        processor: usize,
        records: &'static PendPool<UnitPermit>,
    ) -> Result<Loaded, Error> {
        if self.cancelling.is_some() {
            return Err(Error::State);
        }
        let root = self.root.as_mut().ok_or(Error::State)?;
        if !core::ptr::eq(*self.units.get_or_insert(units), units)
            || root
                .custody
                .execution_binding()
                .native()
                .map_err(Error::Nest)?
                .processor()
                != processor
        {
            return Err(Error::State);
        }
        let target = self.destination;
        if self.cage.is_none() {
            self.cage = Some(target.cage.create().map_err(Error::Cage)?);
        }
        if self.controller.is_none() {
            self.controller = Some(target.controller.create().map_err(Error::Cage)?);
        }
        if matches!(self.local, Local::Pausing) {
            unsafe { root.custody.pause_local() }.map_err(Error::Nest)?;
            self.local = Local::Paused;
        }
        if self.unit.is_none() {
            self.local = Local::Resuming;
            unsafe { root.custody.resume_local() }.map_err(Error::Nest)?;
            let cage = self.cage.as_ref().ok_or(Error::State)?;
            let created = unsafe {
                create_user_local(
                    units,
                    hook::user(self.image),
                    root.custody.execution_binding(),
                    root.permit,
                    cage.reference(),
                )
            };
            self.unit = created.as_ref().ok().copied();
            self.local = Local::Pausing;
            unsafe { root.custody.pause_local() }.map_err(Error::Nest)?;
            self.local = Local::Paused;
            created.map_err(Error::Creation)?;
        }
        let id = self.unit.ok_or(Error::State)?;
        if self.object.is_none() {
            let controller = self.controller.as_ref().ok_or(Error::State)?;
            self.object = Some(
                units
                    .publish_in(id, controller.directory(), &target.position, Fast)
                    .map_err(Error::Permit)?,
            );
        }
        let stop = self
            .object
            .as_ref()
            .ok_or(Error::State)?
            .issue_permit(
                units,
                UnitRights::STOP,
                RootSupply::new(records, &target.stop),
                Fast,
            )
            .map_err(Error::Permit)?;
        Ok(Loaded {
            root: self.root.take().ok_or(Error::State)?,
            id,
            cage: self.cage.take().ok_or(Error::State)?,
            controller: self.controller.take().ok_or(Error::State)?,
            object: self.object.take().ok_or(Error::State)?,
            stop,
            records,
            position: &target.position,
            next: None,
            admission: Admission::Pending,
            stage: Stage::Reap,
            cursor: RecordCursor::default(),
            end: None,
        })
    }
    /// Cancel before delivery. A refused STOP issue has no grant to revoke.
    /// Return the same paused root only after its unsubmitted Unit, any
    /// publication and both directories have actually been returned.
    /// # Safety
    /// Keep the original Loader on this CPU. Never submit the partial Unit.
    #[inline(never)]
    pub unsafe fn cancel(
        &mut self,
        current: &mut Current,
    ) -> Result<Option<&'static mut KernelRoot>, Error> {
        use crate::cross::continuation::ending;
        use Cancel::*;
        let units = current.units;
        if self.units.is_some_and(|pool| !core::ptr::eq(pool, units)) || self.root.is_none() {
            return Err(Error::State);
        }
        let step = *self.cancelling.get_or_insert(Switch);
        let id = || self.unit.ok_or(Error::State);
        let object = || {
            self.object
                .as_ref()
                .ok_or(Error::State)
                .map(PublishedUnit::publication)
        };
        let returned = || {
            self.destination
                .position
                .returned()
                .map_err(Error::Cage)?
                .ok_or(Error::State)
        };
        let next = match step {
            Switch => {
                let root = self.root.as_mut().ok_or(Error::State)?;
                if matches!(self.local, Local::Resuming) {
                    unsafe { root.custody.resume_local() }.map_err(Error::Nest)?;
                    self.local = Local::Pausing;
                }
                if matches!(self.local, Local::Pausing) {
                    unsafe { root.custody.pause_local() }.map_err(Error::Nest)?;
                    self.local = Local::Paused;
                }
                if self.unit.is_some() { Stop } else { Cage }
            }
            Stop => {
                ending::stop_dormant(units, current.room, id()?).map_err(Error::Ending)?;
                End
            }
            End => {
                ending::finish_end(units, current.room, id()?).map_err(Error::Ending)?;
                Reap
            }
            Reap => {
                if let Some(published) = &self.object {
                    published.reap(units, Fast).map_err(Error::Unit)?;
                    Revoke
                } else {
                    units.reap(id()?).map_err(Error::Unit)?;
                    Cage
                }
            }
            Revoke => {
                object()?.revoke(Fast).map_err(Error::Cage)?;
                Detach
            }
            Detach => {
                if object()?.advance(Fast).map_err(Error::Cage)? == ObjectProgress::Detached {
                    Take
                } else {
                    Detach
                }
            }
            Take => {
                if returned()?.take().map_err(Error::Cage)?.unit() != id()? {
                    return Err(Error::State);
                }
                Slot
            }
            Slot => {
                returned()?.retire(Fast).map_err(Error::Cage)?;
                Cage
            }
            Cage => {
                if let Some(cage) = &self.cage {
                    cage.begin_close().map_err(Error::Cage)?;
                    Closing
                } else {
                    Controller
                }
            }
            Closing => {
                if self
                    .cage
                    .as_ref()
                    .ok_or(Error::State)?
                    .advance_close(Fast)
                    .map_err(Error::Cage)?
                    == CloseProgress::Retired
                {
                    Controller
                } else {
                    Closing
                }
            }
            Controller => {
                if let Some(owner) = &self.controller {
                    owner.begin_close().map_err(Error::Cage)?;
                    Final
                } else {
                    Return
                }
            }
            Final => {
                if self
                    .controller
                    .as_ref()
                    .ok_or(Error::State)?
                    .advance_close(Fast)
                    .map_err(Error::Cage)?
                    == CloseProgress::Retired
                {
                    Return
                } else {
                    Final
                }
            }
            Return => return Ok(self.root.take()),
        };
        self.cancelling = Some(next);
        Ok(None)
    }
}

#[derive(Clone, Copy)]
enum Stage {
    Reap,
    Grant,
    Release,
    Publication,
    Detach,
    Records,
    Take,
    Slot,
    Cage,
    Closing,
    Controller,
    Final,
    Root,
    Done,
}

#[derive(Clone, Copy)]
enum Admission {
    Pending,
    Submitted,
    Cancelling,
    Ending,
    Retiring,
}

#[must_use]
pub struct Loaded {
    pub(crate) next: Option<&'static mut Loaded>,
    admission: Admission,
    stage: Stage,
    cursor: RecordCursor,
    end: Option<End>,
    pub(crate) root: &'static mut KernelRoot,
    pub(crate) id: UnitId,
    pub(super) cage: CageOwner,
    controller: CageOwner,
    object: PublishedUnit,
    stop: (HoldingAccess<UnitPermit>, BranchRevoker),
    records: &'static PendPool<UnitPermit>,
    position: &'static ObjectSlot<UnitCustody>,
}
impl Loaded {
    /// Capacity is backpressure. A permanent rejection cancels only this
    /// unsubmitted Unit. Never occupy it or abandon its publication.
    pub(crate) fn advance(
        &mut self,
        units: &UnitPool,
        room: &crate::basis::room::Room,
    ) -> Result<Option<End>, Error> {
        use crate::cross::{admission, continuation::ending};
        self.admission = match self.admission {
            Admission::Pending => match admission::submit(units, room, self.id) {
                Ok(_) => {
                    native_fixture!(@observe { crate::entry::boot::observer::submitted(self,units,room); });
                    Admission::Submitted
                }
                Err(admission::Error::Busy | admission::Error::Capacity) => Admission::Pending,
                Err(_) => Admission::Cancelling,
            },
            // STOP can win before Enter or after a nonterminal Leave.
            // Keep the original publication linked until Ended is certain.
            Admission::Submitted | Admission::Cancelling | Admission::Ending => {
                if ending::finish_if_ending(units, room, self.id).map_err(Error::Ending)? {
                    Admission::Retiring
                } else if matches!(self.admission, Admission::Cancelling) {
                    match ending::stop_dormant(units, room, self.id) {
                        Ok(()) => Admission::Ending,
                        // STOP won between observation and cancellation.
                        Err(ending::Error::UnitNotLive) => Admission::Cancelling,
                        Err(error) => return Err(Error::Ending(error)),
                    }
                } else {
                    self.admission
                }
            }
            Admission::Retiring => return unsafe { self.retire(units) },
        };
        Ok(None)
    }
    pub(crate) fn submitted(&self) -> bool {
        matches!(self.admission, Admission::Submitted)
    }

    pub fn stop(&self) -> HoldingAccess<UnitPermit> {
        self.stop.0
    }
    pub fn id(&self) -> UnitId {
        self.id
    }

    pub fn nest(&self) -> crate::basis::mapping::NestId {
        self.root.custody.id()
    }

    /// # Safety
    /// The exact Unit has departed and no one can enter this private tree
    /// again. Retry on the same Minor until all native effects settle.
    #[inline(never)]
    pub unsafe fn retire(&mut self, units: &UnitPool) -> Result<Option<End>, Error> {
        use Stage::*;
        let publication = self.object.publication();
        self.stage = match self.stage {
            Reap => {
                self.end = Some(self.object.reap(units, Fast).map_err(Error::Unit)?);
                Grant
            }
            Grant => {
                self.stop.1.revoke().map_err(Error::Pend)?;
                Release
            }
            Release => {
                self.stop.0.release().map_err(Error::Pend)?;
                Publication
            }
            Publication => {
                publication.revoke(Fast).map_err(Error::Cage)?;
                Detach
            }
            Detach => match publication.advance(Fast).map_err(Error::Cage)? {
                ObjectProgress::Detached => Records,
                ObjectProgress::Pending => Detach,
                ObjectProgress::AwaitUse(_) => {
                    return Err(Error::Cage(crate::basis::cage::Error::Pending));
                }
            },
            Records => match publication
                .discover_root(self.records, &mut self.cursor, 64)
                .map_err(Error::Cage)?
            {
                RecordDiscovery::Found(record) => {
                    self.cursor = RecordCursor::default();
                    record.reclaim(Fast).map_err(Error::Pend)?;
                    Records
                }
                RecordDiscovery::More => Records,
                RecordDiscovery::End => Take,
            },
            Take => {
                let returned = self
                    .position
                    .returned()
                    .map_err(Error::Cage)?
                    .ok_or(Error::State)?;
                if returned.take().map_err(Error::Cage)?.unit() != self.id {
                    return Err(Error::State);
                }
                Slot
            }
            Slot => {
                self.position
                    .returned()
                    .map_err(Error::Cage)?
                    .ok_or(Error::State)?
                    .retire(Fast)
                    .map_err(Error::Cage)?;
                Cage
            }
            Cage => {
                self.cage.begin_close().map_err(Error::Cage)?;
                Closing
            }
            Closing => {
                if self.cage.advance_close(Fast).map_err(Error::Cage)? == CloseProgress::Retired {
                    Controller
                } else {
                    Closing
                }
            }
            Controller => {
                self.controller.begin_close().map_err(Error::Cage)?;
                Final
            }
            Final => {
                if self.controller.advance_close(Fast).map_err(Error::Cage)?
                    == CloseProgress::Retired
                {
                    Root
                } else {
                    Final
                }
            }
            Root => {
                if unsafe { self.root.retire_user() }.map_err(Error::Nest)? {
                    Done
                } else {
                    Root
                }
            }
            Done => Done,
        };
        Ok(if matches!(self.stage, Done) {
            self.end
        } else {
            None
        })
    }
}

/// Called on the returning Loader's processor, after terminal departure.
/// Each product is supplied once, from its original prepaid position.
pub type Delivery = fn(UnitId) -> Option<&'static mut Loaded>;
