//! Protect the startup admission while the major transfers to its dispatcher.

use {
    crate::{
        basis::{
            pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess},
            room::{AdmissionId, Class, Occupancy, Room, RoomState},
            unit::{UnitId, UnitPermit, UnitRights},
        },
        cross::{
            continuation::{ExecutionEntry, UnitPool, check_dispatchers},
            custody::internal::Binding,
        },
        units::request::StartupRoute,
        utils::sync::treaty::{TurnMode, TurnWorkspace},
    },
    metal::processor::treaty::{self, DispatchSet, ProcessorId},
};

use crate::cross::participation::Error;

#[derive(Clone, Copy)]
pub(crate) struct Startup {
    pub(crate) units: &'static UnitPool,
    pub(crate) room: &'static Room,
    pub(crate) dispatchers: &'static DispatchSet<Occupancy>,
    pub(crate) binding: Binding,
    pub(crate) user_binding: Binding,
    pub(crate) kernel: (UnitId, AdmissionId),
    pub(crate) user: UnitId,
    pub(crate) stop: HoldingAccess<UnitPermit>,
    pub(crate) submit: HoldingAccess<UnitPermit>,
    pub(crate) position: &'static crate::basis::unit::FirstAdmission,
    pub(crate) service: &'static StartupRoute,
}

impl Startup {
    pub(crate) fn prepare(self, major: ProcessorId) -> Result<(), Error> {
        self.checked(major, |_| Ok(()))
    }

    pub(crate) fn seal(self, major: ProcessorId) -> Result<(), Error> {
        if self.dispatchers.resident_processor()? != major {
            return Err(Error::Protection);
        }
        self.checked(major, |room| room.seal(major).map_err(Error::from))
    }

    fn checked(
        self,
        major: ProcessorId,
        commit: impl FnOnce(&mut RoomState) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.room.check_scope(self.units.scope)?;
        check_dispatchers(self.room, self.dispatchers).map_err(|_| Error::Protection)?;
        if treaty::try_current_processor() != Some(major) {
            return Err(Error::Protection);
        }

        self.room.state.acquire(|room| room.check_seal(major))??;
        let service = self
            .service
            .discover(self.units, self.user)
            .map_err(|_| Error::Protection)?;
        let mut workspace = TurnWorkspace::<{ 4 * HOLDING_AUTHORITY_TURNS + 10 }>::new();
        let mut pins = [const { None }; 4 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.submit
            .plan_authority(&mut plan)
            .map_err(|_| Error::Protection)?;
        self.stop
            .plan_authority(&mut plan)
            .map_err(|_| Error::Protection)?;
        service.plan(&mut plan).map_err(|_| Error::Protection)?;
        plan.insert(&self.units.state)
            .map_err(|_| Error::Capacity)?;
        plan.insert(&self.room.state).map_err(|_| Error::Capacity)?;
        self.binding
            .plan(&mut plan)
            .map_err(|_| Error::Protection)?;
        self.user_binding
            .plan(&mut plan)
            .map_err(|_| Error::Protection)?;
        plan.acquire(TurnMode::Slow, |held| {
            let permit = self.submit.resolve(held).map_err(|_| Error::Protection)?;
            let stop = self.stop.resolve(held).map_err(|_| Error::Protection)?;
            if permit.unit() != self.user
                || permit.rights() != UnitRights::SUBMIT
                || stop.unit() != self.user
                || stop.rights() != UnitRights::STOP
            {
                return Err(Error::Protection);
            }
            service
                .check(held, self.user)
                .map_err(|_| Error::Protection)?;
            let (units, room) = held
                .access_pair(&self.units.state, &self.room.state)
                .expect("startup owners");
            room.check_seal(major)?;
            room.check_first_admission(self.kernel, self.user)?;
            let kernel = units.live_binding(self.kernel.0).map_err(|_| Error::Gone)?;
            if !matches!(kernel.entry, ExecutionEntry::Kernel(_))
                || !Self::matches_local(self.binding, kernel, major)
            {
                return Err(Error::Protection);
            }
            let user = units.live_binding(self.user).map_err(|_| Error::Gone)?;
            if !user.awaits(self.position)
                || !matches!(user.entry, ExecutionEntry::User8004(_))
                || !Self::matches_local(self.user_binding, user, major)
                || self.user_binding.context().nest() == self.binding.context().nest()
            {
                return Err(Error::Protection);
            }
            self.user_binding
                .check_open(held)
                .map_err(|_| Error::Protection)?;
            let target = self
                .user_binding
                .native_held(held, true)
                .map_err(|_| Error::Protection)?;
            if target.processor() != major.get() || target.root().is_none() || target.is_current() {
                return Err(Error::Protection);
            }
            let native = self
                .binding
                .check_admission(held)
                .map_err(|_| Error::Protection)?;
            if !treaty::cooperative_ready_in(Some(native)) || !treaty::user::supported() {
                return Err(Error::Unsupported);
            }
            commit(held.access(&self.room.state).expect("startup Room"))
        })?
    }

    fn matches_local(
        expected: Binding,
        unit: &crate::cross::continuation::KernelBinding,
        major: ProcessorId,
    ) -> bool {
        unit.cage.is_some()
            && unit.class == Class::Ordinary
            && unit.affinity.fixed(major)
            && unit
                .memory
                .native()
                .is_some_and(|binding| binding.original.id == expected.original.id)
    }
}
