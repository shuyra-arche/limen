//! Ordinary Room work. Neither dispatcher retains a boot qualification.
use super::{
    execution::ExecutionProvider,
    request::{Grant, ReceiptRights, RouteAccess, RouteSlot, RouteTarget, StartupRoute},
};
use crate::{
    basis::{
        cage::CageOwner,
        pend::PendPool,
        room::{Occupancy, Room},
        unit::{Lifecycle, UnitId},
    },
    cross::{
        continuation::{UnitPool, ending},
        occupancy::{entry, leave},
    },
    utils::sync::treaty::TurnMode::Fast,
};
use core::mem::MaybeUninit;
use limen_treaty::{start, units::execution};
use metal::processor::treaty::{DispatchSet, Terminal};

#[derive(Clone, Copy)]
pub(crate) struct Dispatch {
    pub units: &'static UnitPool,
    pub room: &'static Room,
    pub set: &'static DispatchSet<Occupancy>,
    pub terminal: Terminal,
    pub provider: &'static ExecutionProvider,
    pub route: &'static RouteAccess,
}

impl Dispatch {
    /// Install the first Provider and its bound, paired service. Entry
    /// receives a route description without selecting wire operations.
    ///
    /// # Safety
    /// Only the original Major may issue this resident storage once.
    pub(crate) unsafe fn establish(
        units: &'static UnitPool,
        room: &'static Room,
        set: &'static DispatchSet<Occupancy>,
        terminal: Terminal,
        route_issuer: &CageOwner,
        routes: &'static PendPool<Grant>,
        user: UnitId,
        user_cage: &CageOwner,
    ) -> (Self, &'static StartupRoute, start::RouteDescription) {
        static ROUTE: RouteSlot = RouteSlot::new();
        static mut PROVIDER: MaybeUninit<ExecutionProvider> = MaybeUninit::uninit();
        static mut ACCESS: MaybeUninit<RouteAccess> = MaybeUninit::uninit();
        let provider =
            unsafe { (&mut *(&raw mut PROVIDER)).write(ExecutionProvider::new(units).unwrap()) };
        let consent = user_cage.reserve_initial(2).unwrap();
        let access = provider
            .routes()
            .open(
                route_issuer,
                &ROUTE,
                routes,
                RouteTarget {
                    unit: user,
                    cage: user_cage,
                    receive: consent,
                    rights: ReceiptRights::FULL,
                },
                Fast,
            )
            .unwrap();
        let pair = user_cage
            .receipts()
            .initial_result(consent)
            .unwrap()
            .unwrap();
        user_cage.receipts().forget(consent).unwrap();
        let route = unsafe { (&mut *(&raw mut ACCESS)).write(access) };
        let role_handles = [pair.as_slice()[0], pair.as_slice()[1]];
        let target_cage = user_cage.reference();
        static mut SERVICE: MaybeUninit<StartupRoute> = MaybeUninit::uninit();
        let service: &'static StartupRoute = unsafe {
            (&mut *(&raw mut SERVICE)).write(provider.startup_route(
                route,
                target_cage,
                role_handles,
            ))
        };
        let description = start::RouteDescription {
            contract: execution::CONTRACT,
            major: 1,
            minor: 0,
            class: start::RouteClass::Business,
            identity: route.id().words(),
            route: user_cage.expose_handle(pair.as_slice()[0]).unwrap().word(),
            receipt: user_cage.expose_handle(pair.as_slice()[1]).unwrap().word(),
        };

        (
            Self {
                units,
                room,
                set,
                terminal,
                provider,
                route,
            },
            service,
            description,
        )
    }

    pub fn run(self) -> ! {
        let Self {
            units,
            room,
            set,
            terminal,
            provider,
            route,
        } = self;
        loop {
            if let Some(occupancy) = entry::enter(units, room, set, terminal).expect("Room Enter") {
                let unit = occupancy.unit();
                leave::vacate(units, room, set, occupancy).expect("Room Leave");
                if units.lifecycle(unit) == Ok(Lifecycle::Ending) {
                    ending::finish_end(units, room, unit).expect("Unit End");
                }
                native_fixture!(@observe { crate::entry::boot::observer::after(self,unit); });
            } else {
                native_fixture!(@observe { crate::entry::boot::observer::idle(self); });
                core::hint::spin_loop();
            }
            provider
                .service_call(route, room, set)
                .expect("execution service");
        }
    }
}
