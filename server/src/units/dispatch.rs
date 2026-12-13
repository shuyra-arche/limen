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
        unit::UnitId,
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
    first: UnitId,
    loaded: super::loader::Delivery,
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
        loaded: super::loader::Delivery,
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
                first: user,
                loaded,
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
            ..
        } = self;
        use super::loader::{Error, Loaded};
        let mut pending: Option<&'static mut Loaded> = None;
        let mut closing = false;
        // One prepaid return position on this Minor. A retry must not
        // re-vacate the native receipt or deliver a Loader product twice.
        let mut returned = None;
        loop {
            let mut settling = closing;
            if !closing && user.is_some() && returned != Some(self.first) {
                match ending::finish_if_ending(units, room, self.first) {
                    Ok(true) => {
                        native_fixture!(@observe {crate::entry::boot::observer::original(user.as_ref().unwrap().custody.id());});
                        closing = true;
                    }
                    Ok(false) => (),
                    Err(ending::Error::Busy) => settling = true,
                    Err(error) => terminal.reject(format_args!("FAIL first End {error:?}")),
                }
            }
            if closing && let Some(first) = user.as_deref_mut() {
                let step = unsafe { first.retire_user() }
                    .map(|done| done.then_some(()))
                    .map_err(Error::Nest);
                match progress(step) {
                    Progress::Complete(()) => {
                        user = None;
                        closing = false;
                    }
                    Progress::Advance | Progress::Retry | Progress::Waiting => (),
                    Progress::Rejected(error) => {
                        terminal.reject(format_args!("FAIL first withdrawal {error:?}\n"))
                    }
                }
            }

            // One bounded step per original owner and pass. The local list
            // stays linked on refusal. Dispatch and services can release
            // other obligations between any two visits.
            settling |= closing;
            let pass = visit(
                &mut pending,
                |item| &mut item.next,
                |item| {
                    if returned == Some(item.id()) {
                        return Progress::Retry;
                    }
                    let was_submitted = item.submitted();
                    let step = progress(item.advance(units, room));
                    settling |= !matches!(step, Progress::Complete(_))
                        && (!was_submitted
                            || !item.submitted()
                            || matches!(step, Progress::Retry | Progress::Waiting));
                    step
                },
                |_item, _end| {
                    native_fixture!(@observe {crate::entry::boot::observer::retired(_item.id(),_end);});
                },
            );
            if let Err(error) = pass {
                terminal.reject(format_args!("FAIL local withdrawal {error:?}\n"));
            }
            if returned.is_none() {
                let entered = entry::enter_local(units, room, set, terminal, |origin| {
                    let matches = |root: &crate::entry::boot::KernelRoot| {
                        let binding = root.custody.execution_binding();
                        binding.original.id == origin.original.id
                            && binding.context() == origin.context()
                    };
                    if let Some(first) =
                        user.as_deref_mut().filter(|root| !closing && matches(root))
                    {
                        return Some(&mut first.custody);
                    }
                    let mut cursor = pending.as_deref_mut();
                    while let Some(item) = cursor {
                        if item.submitted() && matches(item.root) {
                            return Some(&mut item.root.custody);
                        }
                        cursor = item.next.as_deref_mut();
                    }
                    None
                });
                let occupancy = match entered {
                    Ok(value) => value,
                    Err(crate::cross::occupancy::Error::Busy) => {
                        self.service();
                        continue;
                    }
                    Err(error) => terminal.reject(format_args!("FAIL Room Enter {error:?}\n")),
                };
                if let Some(occupancy) = occupancy {
                    let unit = occupancy.unit();
                    returned = Some(unit);
                    native_fixture!(@observe {crate::entry::boot::observer::leaving(self,unit,&mut returned);});
                    leave::vacate(units, room, set, occupancy).unwrap_or_else(|error| {
                        terminal.reject(format_args!("FAIL Room Leave {error:?}\n"))
                    });
                } else {
                    if !settling {
                        native_fixture!(@observe { crate::entry::boot::observer::idle(self); });
                    }
                    core::hint::spin_loop();
                }
            }
            if let Some((unit, ended)) = self.finish_return(&mut returned) {
                native_fixture!(@observe {crate::entry::boot::observer::after(self,unit);});
                if ended {
                    if unit == self.first && user.is_some() {
                        native_fixture!(@observe {crate::entry::boot::observer::original(user.as_ref().unwrap().custody.id());});
                        closing = true;
                    }
                    if let Some(item) = (self.loaded)(unit) {
                        native_fixture!(@observe {crate::entry::boot::observer::delivered(self,item);});
                        item.next = pending.take();
                        pending = Some(item);
                    }
                }
            }
            self.service();
        }
    }

    /// One attempt on the outstanding generation. Busy leaves the only
    /// return position intact across service and other withdrawal steps.
    pub(crate) fn finish_return(self, returned: &mut Option<UnitId>) -> Option<(UnitId, bool)> {
        let unit = (*returned)?;
        match ending::finish_if_ending(self.units, self.room, unit) {
            Ok(ended) => returned.take().map(|id| (id, ended)),
            Err(ending::Error::Busy) => None,
            Err(error) => self
                .terminal
                .reject(format_args!("FAIL Unit End {error:?}")),
        }
    }

    fn service(self) {
        let Self {
            provider,
            route,
            room,
            set,
            additional,
            ..
        } = self;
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

use super::loader::Error as SettlementError;

#[derive(Debug)]
enum Progress<T> {
    Advance,
    Retry,
    Waiting,
    Complete(T),
    Rejected(SettlementError),
}

/// Only confirmed pauses can reach ordinary pending work. A hardware
/// refusal must never be treated as a contended logical record.
fn progress<T>(step: Result<Option<T>, SettlementError>) -> Progress<T> {
    use crate::{
        basis::{
            cage::Error as Cage,
            cell::table::{MaterialError, TableError},
            nest::Error as Nest,
            pend::Error as Pend,
            unit::Error as Unit,
        },
        utils::{
            allocator::treaty::{Error as Allocation, pool::Error as Pool},
            sync::treaty::TurnAcquireError::Busy,
        },
    };
    use SettlementError as E;
    use metal::memory::mmu::treaty::AcquireError;
    match step {
        Ok(Some(end)) => Progress::Complete(end),
        Ok(None) => Progress::Advance,
        Err(
            E::Unit(Unit::Inspected | Unit::MembersRemaining)
            | E::Cage(Cage::Pending | Cage::References)
            | E::Pend(Pend::References)
            | E::Nest(Nest::Cage(Cage::Pending | Cage::References) | Nest::Pend(Pend::References)),
        ) => Progress::Waiting,
        Err(
            E::Unit(Unit::Acquire(Busy))
            | E::Ending(ending::Error::Busy)
            | E::Cage(Cage::Acquire(Busy) | Cage::Pool(Pool::Busy))
            | E::Pend(Pend::Acquire(Busy) | Pend::Pool(Pool::Busy))
            | E::Nest(
                Nest::Busy
                | Nest::Acquire(Busy)
                | Nest::Cage(Cage::Acquire(Busy) | Cage::Pool(Pool::Busy))
                | Nest::Pend(Pend::Acquire(Busy) | Pend::Pool(Pool::Busy))
                | Nest::Table(
                    TableError::Acquire(AcquireError::Busy)
                    | TableError::Return(MaterialError::Refund(Allocation::Busy)),
                ),
            ),
        ) => Progress::Retry,
        Err(error) => Progress::Rejected(error),
    }
}

/// Keep every unpaid position linked, including a rejected native
/// operation. Only the exact completed position can be handed back.
fn visit<'a, T, R>(
    mut link: &mut Option<&'a mut T>,
    next: for<'b> fn(&'b mut T) -> &'b mut Option<&'a mut T>,
    mut advance: impl FnMut(&mut T) -> Progress<R>,
    mut complete: impl FnMut(&mut T, R),
) -> Result<(), SettlementError> {
    while let Some(step) = link.as_deref_mut().map(&mut advance) {
        match step {
            Progress::Complete(result) => {
                let owner = link.take().ok_or(SettlementError::State)?;
                *link = next(owner).take();
                complete(owner, result);
            }
            Progress::Rejected(error) => return Err(error),
            Progress::Retry | Progress::Advance | Progress::Waiting => {
                link = next(link.as_deref_mut().ok_or(SettlementError::State)?);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/units/dispatch.rs"]
mod tests;
