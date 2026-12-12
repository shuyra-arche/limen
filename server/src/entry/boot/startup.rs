//! Protect the startup admission while the major transfers to its dispatcher.

use {
    crate::{
        basis::{
            pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS},
            room::{AdmissionId, Class, Occupancy, Room, RoomState},
            unit::UnitId,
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
    pub(crate) kernel: (UnitId, AdmissionId),
    pub(crate) user: UnitId,
    pub(crate) service: StartupRoute,
}

impl Startup {
    pub(crate) fn prepare(self, major: ProcessorId) -> Result<(), Error> {
        self.checked(major, |_| Ok(()))
    }

    pub(crate) fn seal(self, major: ProcessorId) -> Result<(), Error> {
        if self.dispatchers.resident_processor()? != major {
            return Err(Error::Protection);
        }
        self.checked(major, |room| {
            room.seal(major, self.kernel, self.user)
                .map_err(Error::from)
        })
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
        let mut workspace = TurnWorkspace::<{ 2 * HOLDING_AUTHORITY_TURNS + 7 }>::new();
        let mut pins = [const { None }; 2 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        service.plan(&mut plan).map_err(|_| Error::Protection)?;
        plan.insert(&self.units.state)
            .map_err(|_| Error::Capacity)?;
        plan.insert(&self.room.state).map_err(|_| Error::Capacity)?;
        self.binding
            .plan(&mut plan)
            .map_err(|_| Error::Protection)?;
        plan.acquire(TurnMode::Slow, |held| {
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
                || !self.matches_local(kernel, major)
            {
                return Err(Error::Protection);
            }
            let user = units.live_binding(self.user).map_err(|_| Error::Gone)?;
            if !matches!(user.entry, ExecutionEntry::User8004(_))
                || !self.matches_local(user, major)
            {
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
        self,
        unit: &crate::cross::continuation::KernelBinding,
        major: ProcessorId,
    ) -> bool {
        unit.cage.is_some()
            && unit.class == Class::Ordinary
            && unit.affinity.fixed(major)
            && unit
                .memory
                .native()
                .is_some_and(|binding| binding.original.id == self.binding.original.id)
    }
}
