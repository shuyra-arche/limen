//! Ordinary Room work. Neither dispatcher retains a boot qualification.
use super::{
    delivery::{
        self, Domain,
        startup::{Install, Mailbox},
    },
    execution::ExecutionProvider,
    loader::{Loaded, Loading},
    request::{Grant, ReceiptRights, RouteAccess, RouteSlot, RouteTarget, StartupRoute},
};
use crate::{
    basis::{
        cage::{CageOwner, LocalHandle},
        pend::PendPool,
        room::{Occupancy, Room},
        unit::{FirstAdmission, UnitId, UnitPermit},
    },
    cross::{
        continuation::{UnitPool, ending},
        occupancy::{entry, leave},
    },
    utils::sync::treaty::TurnMode::Fast,
};
use core::mem::MaybeUninit;
use limen_treaty::start;
use metal::processor::treaty::{DispatchSet, Terminal};

/// One prepaid startup route with independent request and return storage.
pub struct Service {
    position: Position,
    source: Source,
}

enum Source {
    Execution(MaybeUninit<ExecutionProvider>),
    Delivery(&'static mut dyn Install, Target),
}

enum Target {
    External(&'static CageOwner),
    Local(&'static mut Partner),
}

/// A second dormant User. Its ordinary Loader owns the Cage, publication,
/// STOP and private root through final retirement.
pub struct Partner {
    loading: Loading,
    loaded: MaybeUninit<Loaded>,
    position: Position,
    write: fn([u64; 2], start::RouteDescription),
}

impl Partner {
    /// The image writes the local grants and route into this User's
    /// immutable Start before closing its only writer and entering Seal.
    pub fn new(loading: Loading, write: fn([u64; 2], start::RouteDescription)) -> Self {
        Self {
            loading,
            loaded: MaybeUninit::uninit(),
            position: Position::new(),
            write,
        }
    }
}

struct Position {
    slot: RouteSlot,
    access: MaybeUninit<RouteAccess>,
}

impl Service {
    /// Additional trusted delivery service. Founding consumes the exact
    /// materials once, before publishing any dispatcher. Its two business
    /// handles follow the Work handles in Start, in service order.
    pub fn delivery<const N: usize, const R: usize, const H: usize>(
        material: &'static mut delivery::Startup<N, R, H>,
    ) -> Self {
        let peer = material.peer;
        Self {
            source: Source::Delivery(material, Target::External(peer)),
            ..Self::new()
        }
    }
    /// Only the original dispatcher receives this User's private root.
    pub fn paired<const N: usize, const R: usize, const H: usize>(
        material: &'static mut delivery::Startup<N, R, H, ()>,
        peer: &'static mut Partner,
    ) -> Self {
        Self {
            source: Source::Delivery(material, Target::Local(peer)),
            ..Self::new()
        }
    }
    pub(crate) fn paired_user(&self) -> bool {
        matches!(self.source, Source::Delivery(_, Target::Local(_)))
    }
    pub(crate) fn handles(&self) -> usize {
        match self.source {
            Source::Delivery(..) => 2,
            Source::Execution(_) => 0,
        }
    }

    pub const fn new() -> Self {
        Self {
            position: Position::new(),
            source: Source::Execution(MaybeUninit::uninit()),
        }
    }
}
impl Default for Service {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy)]
enum Driver {
    Execution(&'static ExecutionProvider),
    Delivery(Domain, &'static dyn Mailbox),
}
impl Driver {
    fn routes(self) -> &'static super::request::Routes {
        match self {
            Self::Execution(provider) => provider.routes(),
            Self::Delivery(domain, provider) => provider.routes(domain),
        }
    }
}

#[derive(Clone, Copy)]
pub struct Endpoint {
    provider: Driver,
    pub(crate) route: &'static RouteAccess,
    pub(crate) peer: Option<&'static RouteAccess>,
}

#[derive(Clone, Copy)]
pub(crate) struct Dispatch {
    first: UnitId,
    pub(crate) first_cage: &'static CageOwner,
    loaded: super::loader::Delivery,
    pub units: &'static UnitPool,
    pub room: &'static Room,
    pub set: &'static DispatchSet<Occupancy>,
    pub terminal: Terminal,
    pub provider: &'static ExecutionProvider,
    pub route: &'static RouteAccess,
    pub additional: &'static [Endpoint],
}

impl Position {
    const fn new() -> Self {
        Self {
            slot: RouteSlot::new(),
            access: MaybeUninit::uninit(),
        }
    }

    fn open(
        &'static mut self,
        provider: Driver,
        route_issuer: &CageOwner,
        routes: &'static PendPool<Grant>,
        user: UnitId,
        user_cage: &CageOwner,
    ) -> (
        &'static RouteAccess,
        [LocalHandle; 2],
        start::RouteDescription,
    ) {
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
        let contract = provider.routes().describe_route(route.id());
        let description = start::RouteDescription {
            contract: contract.contract.get(),
            major: contract.major,
            minor: contract.minor,
            class: contract.class,
            identity: contract.identity,
            route: user_cage.expose_handle(pair.as_slice()[0]).unwrap().word(),
            receipt: user_cage.expose_handle(pair.as_slice()[1]).unwrap().word(),
        };

        (route, role_handles, description)
    }
}

impl Service {
    fn open(
        &'static mut self,
        units: &'static UnitPool,
        records: &'static PendPool<UnitPermit>,
        route_issuer: &CageOwner,
        routes: &'static PendPool<Grant>,
        user: UnitId,
        user_cage: &CageOwner,
        handles: &mut [u64],
        waiting: &mut Option<&'static mut Loaded>,
    ) -> (Endpoint, [LocalHandle; 2], start::RouteDescription) {
        let mut peer = None;
        let provider = match &mut self.source {
            Source::Execution(storage) => {
                Driver::Execution(storage.write(ExecutionProvider::new(units).unwrap()))
            }
            Source::Delivery(input, Target::External(cage)) => {
                let (domain, mailbox, _) = input.install(units, user_cage, cage, handles);
                Driver::Delivery(domain, mailbox)
            }
            Source::Delivery(input, Target::Local(partner)) => {
                let cpu = metal::processor::treaty::try_current_processor().unwrap();
                // The trusted image retains both switch paths and the original
                // frozen leaves until this ordinary Loader product retires.
                let loaded = partner.loaded.write(
                    unsafe { partner.loading.load_on(units, cpu.get(), records) }
                        .expect("prepaid peer User"),
                );
                let (domain, mailbox, words) =
                    input.install(units, user_cage, &loaded.cage, handles);
                let (access, _, description) = partner.position.open(
                    Driver::Delivery(domain.other(), mailbox),
                    route_issuer,
                    routes,
                    loaded.id(),
                    &loaded.cage,
                );
                (partner.write)(words, description);
                peer = Some(access);
                loaded.next = waiting.take();
                *waiting = Some(loaded);
                Driver::Delivery(domain, mailbox)
            }
        };
        let (route, role_handles, description) =
            self.position
                .open(provider, route_issuer, routes, user, user_cage);
        (
            Endpoint {
                provider,
                route,
                peer,
            },
            role_handles,
            description,
        )
    }
}

impl Dispatch {
    /// The first route is the mandatory first-Enter dependency. Every
    /// additional service progresses under the same ordinary dispatcher.
    pub(crate) fn establish(
        loaded: super::loader::Delivery,
        records: &'static PendPool<UnitPermit>,
        waiting: &mut Option<&'static mut Loaded>,
        units: &'static UnitPool,
        room: &'static Room,
        set: &'static DispatchSet<Occupancy>,
        terminal: Terminal,
        route_issuer: &CageOwner,
        routes: &'static PendPool<Grant>,
        user: UnitId,
        user_cage: &'static CageOwner,
        mut handles: &mut [u64],
        services: &'static mut [Service],
        positions: &'static mut [MaybeUninit<Endpoint>],
        descriptions: &mut [MaybeUninit<start::RouteDescription>],
    ) -> (Self, StartupRoute) {
        assert!(
            !services.is_empty()
                && services.len() == positions.len()
                && services.len() == descriptions.len()
        );
        let mut first_pair = None;
        for ((service, position), description) in services
            .iter_mut()
            .zip(positions.iter_mut())
            .zip(descriptions)
        {
            let (words, remaining) = handles.split_at_mut(service.handles());
            handles = remaining;
            let (endpoint, pair, route) = service.open(
                units,
                records,
                route_issuer,
                routes,
                user,
                user_cage,
                words,
                waiting,
            );
            first_pair.get_or_insert(pair);
            position.write(endpoint);
            description.write(route);
        }
        assert!(handles.is_empty());
        // Every position was initialized once by the zipped, equal-length walk.
        let (primary, additional) = unsafe { positions.assume_init_ref() }
            .split_first()
            .unwrap();
        let Driver::Execution(provider) = primary.provider else {
            unreachable!("checked first service")
        };
        // Only the first Execution pair participates in Seal and first Enter.
        let service =
            provider.startup_route(primary.route, user_cage.reference(), first_pair.unwrap());
        (
            Self {
                first: user,
                first_cage: user_cage,
                loaded,
                units,
                room,
                set,
                terminal,
                provider,
                route: primary.route,
                additional,
            },
            service,
        )
    }

    pub fn run(
        self,
        mut user: Option<&mut crate::entry::boot::KernelRoot>,
        initial: Option<(&'static FirstAdmission, &'static mut Loaded)>,
    ) -> ! {
        let Self {
            units,
            room,
            set,
            terminal,
            ..
        } = self;
        use super::loader::Error;
        let (mut first_submit, mut pending) = initial.unzip();
        let mut closing = false;
        // Only the dispatcher carrying the original private User root also
        // owns that User's dedicated business Cage. A peer has its own owner.
        let local = user.is_some();
        let mut cage = local.then_some(self.first_cage);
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
                    Progress::Complete(()) => user = None,
                    Progress::Advance | Progress::Retry | Progress::Waiting => (),
                    Progress::Rejected(error) => {
                        terminal.reject(format_args!("FAIL first withdrawal {error:?}\n"))
                    }
                }
            }

            if closing && let Some(owner) = cage {
                // End removed the original binding. Releasing the surviving
                // local Handles lets autonomous provider retirement make progress.
                let step = owner
                    .begin_close()
                    .and_then(|()| owner.advance_close(Fast))
                    .map(|state| {
                        (state == crate::basis::cage::CloseProgress::Retired).then_some(())
                    })
                    .map_err(Error::Cage);
                match progress(step) {
                    Progress::Complete(()) => cage = None,
                    Progress::Advance | Progress::Retry | Progress::Waiting => (),
                    Progress::Rejected(error) => {
                        terminal.reject(format_args!("FAIL first Cage withdrawal {error:?}\n"))
                    }
                }
            }
            closing &= user.is_some() || cage.is_some();

            // One bounded step per original owner and pass. The local list
            // stays linked on refusal. Dispatch and services can release
            // other obligations between any two visits.
            settling |= closing;
            // Reserve Room capacity for K's first Submit. Its sequence only
            // gates attempts. Each Loaded must still obtain ordinary admission.
            first_submit.take_if(|first| first.decision().is_some());
            let pass = visit(
                &mut pending,
                |item| &mut item.next,
                |item| {
                    if first_submit.is_some() {
                        settling = true;
                        return Progress::Waiting;
                    }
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
                        binding.original.id == origin.original.id && binding.deck() == origin.deck()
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
                        self.service(local);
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
                native_fixture!(@observe {crate::entry::boot::observer::after(self,unit,ended);});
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
            self.service(local);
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

    fn service(self, local: bool) {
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
            match endpoint.provider {
                Driver::Execution(provider) => {
                    provider
                        .service_call(endpoint.route, room, set)
                        .expect("additional execution service");
                }
                // Only this original processor funds the full delivery Turn.
                Driver::Delivery(..) if !local => continue,
                Driver::Delivery(domain, provider) => {
                    // A transient refusal on one Route cannot suppress the
                    // other Route's service or hide a permanent failure.
                    for (side, route) in [
                        (domain, Some(endpoint.route)),
                        (domain.other(), endpoint.peer),
                    ] {
                        match provider.service(side, route, room, set) {
                            Ok(_)
                            | Err(super::DispatchError::Room(crate::basis::room::Error::Busy)) => {
                                ()
                            }
                            Err(err) => self
                                .terminal
                                .reject(format_args!("FAIL delivery service {err:?}")),
                        }
                    }
                }
            }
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
