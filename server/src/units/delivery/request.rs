//! The original caller, route, role publications, transfer and both results
//! are checked under a single ordered Turn. Discovery carries no authority.
use super::{
    Body, Command, Domain, Provider, Role,
    capture::{Action, Terms},
    history::Original,
    receive::{Destination, Exports, reject_copy},
};
use crate::{
    basis::{
        cage::{BindingRef, Published},
        copy,
        pend::{
            self, DeliveryMode, HoldingAccess,
            role::{Class, Target},
        },
        room::{Occupancy, Room},
    },
    units::request::{
        Admission, Decision, DispatchError, Grant, Incoming, Operation, Rejection, RouteAccess,
        reject_cage, reject_pend,
    },
    utils::sync::treaty::{TurnAccess, TurnMode, TurnWorkspace},
};
use limen_treaty::{model::Handle, units::delivery::RequestKey};
use metal::processor::treaty::DispatchSet;

#[derive(Clone, Copy, PartialEq)]
enum Operand {
    Role(Role),
    Queue(HoldingAccess<copy::Permit>),
    None,
}
#[derive(Clone, Copy, PartialEq)]
struct Inputs {
    route: HoldingAccess<Grant>,
    role: Role,
    operand: Operand,
}

fn inputs(
    held: &mut TurnAccess<'_>,
    request: Incoming,
    binding: BindingRef,
    command: Command,
) -> Result<Inputs, Rejection> {
    let cage = request.cage;
    let binding = Some(binding);
    let local = |held: &mut TurnAccess<'_>, word: Handle| {
        cage.wire_handle(held, word, binding).map_err(reject_cage)
    };
    let role = |held: &mut TurnAccess<'_>, word| {
        let handle = local(held, word)?;
        cage.holding(held, handle, binding).map_err(reject_cage)
    };
    Ok(Inputs {
        route: cage
            .holding(held, request.entry, binding)
            .map_err(reject_cage)?,
        role: role(held, command.authority())?,
        operand: match command {
            Command::Reserve(_, h, _) | Command::Deliver(h, ..) => Operand::Role(role(held, h)?),
            Command::Pull(h, _) => {
                let handle = local(held, h)?;
                Operand::Queue(cage.holding(held, handle, binding).map_err(reject_cage)?)
            }
            _ => Operand::None,
        },
    })
}

#[derive(Clone, Copy)]
struct Head {
    message: copy::MessageId,
    payload: copy::Payload,
    exports: Exports,
}
impl<const N: usize, const R: usize, const H: usize> Provider<N, R, H> {
    fn authority(&self, command: Command) -> (&Published<Target>, Class) {
        match command {
            Command::Reserve(..)
            | Command::Cancel(_)
            | Command::InspectReceive(_)
            | Command::ForgetReceive(_) => (&self.roles.receive, Class::RECEIVE),
            _ => (&self.roles.deliver, Class::DELIVER),
        }
    }

    pub fn service_call(
        &self,
        domain: Domain,
        route: &RouteAccess,
        room: &Room,
        dispatchers: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        let routes = self.routes(domain);
        let mut committed = false;
        if let Some(pending @ (_, request)) = routes.pending_call(route, room, dispatchers)? {
            committed = match request.operation {
                Operation::Inspect => routes.inspect(route, room, pending)?,
                Operation::Delivery(command) => {
                    self.commit(domain, route, room, pending, command)?
                }
                _ => return Err(crate::units::request::Error::Denied.into()),
            };
        }
        Ok(routes.deliver_call(route, room, dispatchers)? || committed)
    }

    fn commit(
        &self,
        domain: Domain,
        route: &RouteAccess,
        room: &Room,
        pending: (u64, Incoming),
        command: Command,
    ) -> Result<bool, DispatchError> {
        let routes = self.routes(domain);
        let (sequence, request) = pending;
        let mut probe = TurnWorkspace::<2>::new();
        let mut plan = probe.plan();
        request.cage.plan(&mut plan);
        plan.include(&routes.units.state);
        let found = plan.acquire(TurnMode::Slow, |held| {
            let binding = routes.call_cage(held, request.call.unit(), request.cage)?;
            inputs(held, request, binding, command)
        })?;
        let mut work = TurnWorkspace::<{ 3 * pend::HOLDING_TURNS + 18 }>::new();
        let mut pins = [const { None }; 3 * pend::HOLDING_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        route.plan_call(&mut plan);
        request.cage.plan(&mut plan);
        plan.include(&routes.units.state);
        plan.include(&room.state);
        let (owner, class) = self.authority(command);
        owner.plan_role(&mut plan);
        let history = self.history(domain);
        let found = found.and_then(|v| {
            v.route.plan_authority(&mut plan).map_err(reject_pend)?;
            v.role.plan(&mut plan).map_err(reject_pend)?;
            let mut head = None;
            if !matches!(
                command,
                Command::InspectDelivery(..) | Command::ForgetDelivery(..)
            ) {
                self.owner.plan(&mut plan);
                plan.include(&self.receives);
            }
            if class == Class::DELIVER {
                plan.include(&history.0)
            }
            match (command, v.operand) {
                (Command::Reserve(_, _, terms), Operand::Role(branch)) => {
                    self.roles.branch.plan_role(&mut plan);
                    branch.plan_authority(&mut plan).map_err(reject_pend)?;
                    if !matches!(terms, Terms::Grant(..)) {
                        self.messages
                            .as_ref()
                            .ok_or(Rejection::Unsupported)?
                            .queue
                            .plan(&mut plan);
                    }
                }
                (Command::Deliver(_, _, action), Operand::Role(source)) => {
                    let subject = self.subject.as_ref().ok_or(Rejection::Unsupported)?;
                    subject.target.plan_role(&mut plan);
                    source.plan(&mut plan).map_err(reject_pend)?;
                    if matches!(action, Action::Derive(_)) {
                        subject.records.plan_publication(&mut plan)
                    }
                }
                (Command::Pull(_, address), Operand::Queue(source)) => {
                    let messages = self.messages.as_ref().ok_or(Rejection::Unsupported)?;
                    source.plan_authority(&mut plan).map_err(reject_pend)?;
                    let destination = self
                        .receives
                        .acquire(|table| table.get(address.key))
                        .map_err(Rejection::from)??
                        .destination;
                    let Destination::Copy(destination) = destination else {
                        return Err(Rejection::Denied);
                    };
                    messages.queue.plan(&mut plan);
                    let (message, publi) = messages
                        .queue
                        .discover_head(messages.id)
                        .map_err(reject_copy)?;
                    if let copy::Payload::Snapshot(p) = publi.payload {
                        p.plan_delivery(&mut plan, destination.wants_bytes())
                            .map_err(reject_copy)?;
                    }
                    let (id, producer) =
                        (messages.identify)(message, publi.producer).ok_or(Rejection::Stale)?;
                    if id == [0, 0] || producer == [0, 0] {
                        return Err(Rejection::Stale);
                    }
                    head = Some(Head {
                        message,
                        payload: publi.payload,
                        exports: Exports {
                            message: id,
                            producer,
                            handles: [0; 2],
                        },
                    });
                }
                _ => (),
            }
            Ok((v, head))
        });
        plan.acquire(TurnMode::Slow, |held| {
            routes.decide(held, route, room, pending, |held| {
                let (v, head) = found?;
                let binding = routes.check_route(route, held, request, v.route)?;
                if inputs(held, request, binding, command)? != v {
                    return Err(Rejection::Stale);
                }
                owner.role_held(held, v.role, class).map_err(reject_cage)?;
                if class == Class::RECEIVE && request.cage != self.owner {
                    return Err(Rejection::Denied);
                }
                let key = RequestKey {
                    route: route.id().words(),
                    sequence,
                };
                let decision = match (command, v.operand) {
                    (Command::Reserve(_, _, terms), Operand::Role(branch)) => {
                        self.roles
                            .branch
                            .role_held(held, branch, Class::BRANCH)
                            .map_err(reject_cage)?;
                        self.reserve(held, binding, terms)?
                    }
                    (
                        Command::InspectReceive(_) | Command::ForgetReceive(_) | Command::Cancel(_),
                        _,
                    ) => self.receipt(held, binding, command)?,
                    (Command::InspectDelivery(a, k) | Command::ForgetDelivery(a, k), _) => {
                        let forget = matches!(command, Command::ForgetDelivery(..));
                        history.inspect(held, v.role, a.key, k, forget)?;
                        if forget {
                            Decision::Done
                        } else {
                            Decision::Body(Body::new(&[2, 8, 1]))
                        }
                    }
                    (Command::Deliver(_, address, _) | Command::Pull(_, address), _) => {
                        let entry = held.access(&self.receives).unwrap().get(address.key)?;
                        let original = Original {
                            key: address.key,
                            request: key,
                            binding: request.call.unit().binding(),
                            receive: entry.destination.receive(),
                        };
                        let exports = history.publish(held, v.role, original, |held| {
                            match (command, v.operand, entry.destination) {
                                (
                                    Command::Deliver(_, _, action),
                                    Operand::Role(source),
                                    Destination::Grant(receive, ceiling),
                                ) => {
                                    let subject =
                                        self.subject.as_ref().ok_or(Rejection::Unsupported)?;
                                    let limit = subject
                                        .target
                                        .role_held(held, source, subject.class)
                                        .map_err(reject_cage)?;
                                    let output = match action {
                                        Action::Derive(child) => child,
                                        _ => limit,
                                    };
                                    if !ceiling.includes(output) {
                                        return Err(Rejection::Denied);
                                    }
                                    let destination = self
                                        .owner
                                        .grant_destination(held, receive)
                                        .map_err(reject_cage)?;
                                    self.owner.check_exports(held, 1).map_err(reject_cage)?;
                                    let handle = match action {
                                        Action::Derive(child) => {
                                            v.role
                                                .check_joint_edges(held, source)
                                                .map_err(reject_pend)?;
                                            subject
                                                .target
                                                .derive_role_held(
                                                    held,
                                                    source,
                                                    subject.class,
                                                    destination,
                                                    child,
                                                    subject.records,
                                                )
                                                .map_err(reject_cage)?
                                                .0
                                        }
                                        Action::Share | Action::Transfer => subject
                                            .target
                                            .deliver_role_held(
                                                held,
                                                source,
                                                subject.class,
                                                destination,
                                                if action == Action::Share {
                                                    DeliveryMode::Share
                                                } else {
                                                    DeliveryMode::Transfer
                                                },
                                            )
                                            .map_err(reject_cage)?,
                                    };
                                    Ok(Exports {
                                        handles: [
                                            self.owner.export_installed(held, handle).word(),
                                            0,
                                        ],
                                        ..Exports::default()
                                    })
                                }
                                (
                                    Command::Pull(..),
                                    Operand::Queue(source),
                                    Destination::Copy(destination),
                                ) => {
                                    let Head {
                                        message,
                                        payload,
                                        mut exports,
                                    } = head.ok_or(Rejection::Stale)?;
                                    if !destination.wants_bytes() {
                                        self.owner.check_exports(held, 2).map_err(reject_cage)?
                                    }
                                    self.messages
                                        .as_ref()
                                        .unwrap()
                                        .queue
                                        .pull_held(held, message, payload, source, destination)
                                        .map_err(reject_copy)?;
                                    if !destination.wants_bytes() {
                                        let (_, _, handles) = destination
                                            .read_bound(held, entry.binding)
                                            .expect("original bound delivery");
                                        exports.handles = handles
                                            .expect("delivered pair")
                                            .map(|h| self.owner.export_installed(held, h).word());
                                    }
                                    Ok(exports)
                                }
                                _ => Err(Rejection::Denied),
                            }
                        })?;
                        held.access(&self.receives)
                            .unwrap()
                            .publish(address.key, exports);
                        Decision::Word(1)
                    }
                    _ => return Err(Rejection::Denied),
                };
                Ok(Admission::Immediate(decision))
            })
        })?
    }
}
