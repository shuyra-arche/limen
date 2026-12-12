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

/// One prepaid execution service, including independent request and return storage.
pub struct Service {
    slot: RouteSlot,
    provider: MaybeUninit<ExecutionProvider>,
    access: MaybeUninit<RouteAccess>,
    startup: MaybeUninit<StartupRoute>,
}

impl Service {
    pub const fn new() -> Self {
        Self {
            slot: RouteSlot::new(),
            provider: MaybeUninit::uninit(),
            access: MaybeUninit::uninit(),
            startup: MaybeUninit::uninit(),
        }
    }
}
impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
pub struct Endpoint {
    provider: &'static ExecutionProvider,
    pub(crate) route: &'static RouteAccess,
    service: &'static StartupRoute,
}

#[derive(Clone, Copy)]
pub(crate) struct Dispatch {
    pub units: &'static UnitPool,
    pub room: &'static Room,
    pub set: &'static DispatchSet<Occupancy>,
    pub terminal: Terminal,
    pub provider: &'static ExecutionProvider,
    pub route: &'static RouteAccess,
    pub additional: &'static [Endpoint],
}

impl Service {
    fn open(
        &'static mut self,
        units: &'static UnitPool,
        route_issuer: &CageOwner,
        routes: &'static PendPool<Grant>,
        user: UnitId,
        user_cage: &CageOwner,
    ) -> (Endpoint, start::RouteDescription) {
        let provider = self.provider.write(ExecutionProvider::new(units).unwrap());
        let consent = user_cage.reserve_initial(2).unwrap();
        let access = provider
            .routes()
            .open(
                route_issuer,
                &self.slot,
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
        let route = self.access.write(access);
        let role_handles = [pair.as_slice()[0], pair.as_slice()[1]];
        let target_cage = user_cage.reference();
        let service = self
            .startup
            .write(provider.startup_route(route, target_cage, role_handles));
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
            Endpoint {
                provider,
                route,
                service,
            },
            description,
        )
    }
}

impl Dispatch {
    /// The first route is the mandatory first-Enter dependency. Every
    /// additional service progresses under the same ordinary dispatcher.
    pub(crate) fn establish(
        units: &'static UnitPool,
        room: &'static Room,
        set: &'static DispatchSet<Occupancy>,
        terminal: Terminal,
        route_issuer: &CageOwner,
        routes: &'static PendPool<Grant>,
        user: UnitId,
        user_cage: &CageOwner,
        services: &'static mut [Service],
        positions: &'static mut [MaybeUninit<Endpoint>],
        descriptions: &mut [MaybeUninit<start::RouteDescription>],
    ) -> (Self, &'static StartupRoute) {
        assert!(
            !services.is_empty()
                && services.len() == positions.len()
                && services.len() == descriptions.len()
        );
        for ((service, position), description) in services
            .iter_mut()
            .zip(positions.iter_mut())
            .zip(descriptions)
        {
            let (endpoint, route) = service.open(units, route_issuer, routes, user, user_cage);
            position.write(endpoint);
            description.write(route);
        }
        // Every position was initialized once by the zipped, equal-length walk.
        let (primary, additional) = unsafe { positions.assume_init_ref() }
            .split_first()
            .unwrap();
        (
            Self {
                units,
                room,
                set,
                terminal,
                provider: primary.provider,
                route: primary.route,
                additional,
            },
            primary.service,
        )
    }

    pub fn run(self, mut user: Option<&mut crate::entry::boot::KernelRoot>) -> ! {
        let Self {
            units,
            room,
            set,
            terminal,
            provider,
            route,
            additional,
        } = self;
        loop {
            if let Some(occupancy) = entry::enter_local(
                units,
                room,
                set,
                terminal,
                user.as_deref_mut().map(|root| &mut root.custody),
            )
            .expect("Room Enter")
            {
                let unit = occupancy.unit();
                leave::vacate(units, room, set, occupancy).expect("Room Leave");
                if units.lifecycle(unit) == Ok(Lifecycle::Ending) {
                    ending::finish_end(units, room, unit).expect("Unit End");
                }
                native_fixture!(@observe { crate::entry::boot::observer::after(self,unit); });
            } else {
                native_fixture!(@observe { crate::entry::boot::observer::idle(self,user.as_deref_mut()); });
                core::hint::spin_loop();
            }
            provider
                .service_call(route, room, set)
                .expect("execution service");
            for endpoint in additional {
                endpoint
                    .provider
                    .service_call(endpoint.route, room, set)
                    .expect("additional execution service");
            }
        }
    }
}
