//! Protect the startup admission while the major transfers to its dispatcher.

use {
    crate::{
        basis::{
            pend::{HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess},
            room::{AdmissionId, Class, Occupancy, Room},
            unit::{UnitId, UnitPermit, UnitRights},
        },
        cross::{
            admission,
            continuation::{Current, ExecutionEntry, UnitPool, check_dispatchers},
            custody::internal::Binding,
            holding::{HoldingSource, unit::authorize},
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
    pub(crate) fn check(self, major: ProcessorId, publish: bool) -> Result<(), Error> {
        self.room.check_scope(self.units.scope)?;
        check_dispatchers(self.room, self.dispatchers).map_err(|_| Error::Protection)?;
        if treaty::try_current_processor() != Some(major) {
            return Err(Error::Protection);
        }
        if publish && self.dispatchers.resident_processor()? != major {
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
            if publish {
                held.access(&self.room.state).expect("startup Room").seal(
                    major,
                    self.kernel,
                    self.user,
                )?;
            }
            Ok(())
        })?
    }

    pub(crate) fn submit_user(
        self,
        current: &Current,
        authority: HoldingAccess<UnitPermit>,
    ) -> Result<AdmissionId, admission::Error> {
        if !core::ptr::eq(self.units, current.units) || !core::ptr::eq(self.room, current.room) {
            return Err(admission::Error::Denied);
        }
        let occupancy = current.occupancy().map_err(|_| admission::Error::Denied)?;
        let service = self
            .service
            .discover(self.units, self.user)
            .map_err(|_| admission::Error::Denied)?;
        let authority = HoldingSource::from(authority).discover()?;
        let mut workspace = TurnWorkspace::<{ 3 * HOLDING_AUTHORITY_TURNS + 4 }>::new();
        let mut pins = [const { None }; 3 * HOLDING_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        service
            .plan(&mut plan)
            .map_err(|_| admission::Error::Denied)?;
        authority.plan_authority(&mut plan)?;
        let _ = plan.insert(&self.units.state);
        let _ = plan.insert(&self.room.state);
        plan.acquire(TurnMode::Slow, |held| {
            let (user, _) = authorize(&authority, held, UnitRights::SUBMIT)?;
            if user != self.user {
                return Err(admission::Error::Denied);
            }
            service
                .check(held, user)
                .map_err(|_| admission::Error::Denied)?;
            let (units, room) = held
                .access_pair(&self.units.state, &self.room.state)
                .expect("startup owners");
            room.submit_first_user(occupancy, user, |room| {
                admission::submit_held(units, room, user)
            })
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
