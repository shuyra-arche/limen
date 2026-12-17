//! The original caller, route, role publications, transfer and both results
//! are checked under a single ordered Turn. Discovery carries no authority.
use super::{
    Body, Command, Domain, Provider, Role,
    capture::{Action, Terms},
    history::Original,
    receive::{Destination, Exports, reject_copy},
    reclaimed,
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
    Pair(Role, Role),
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
            Command::Open(p, t, _) => Operand::Pair(role(held, p)?, role(held, t)?),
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
    producer: copy::ProducerId,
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
        // One bounded reclamation step per domain, even without a new Call.
        // A temporarily busy reaper cannot block an existing return.
        let retired = reclaimed(self.advance_history(domain))?;
        let reaped = reclaimed(self.advance_receives())?;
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
        Ok(routes.deliver_call(route, room, dispatchers)? || committed || retired || reaped)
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
        let mut work = TurnWorkspace::<{ 4 * pend::HOLDING_TURNS + 18 }>::new();
        let mut pins = [const { None }; 4 * pend::HOLDING_PINS];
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
            // Only creating or removing a delivery registration edits the
            // role's edge supply. Open only verifies this role's authority.
            match command {
                Command::Deliver(..) | Command::Pull(..) | Command::ForgetDelivery(..) => {
                    v.role.plan(&mut plan)
                }
                _ => v.role.plan_authority(&mut plan),
            }
            .map_err(reject_pend)?;
            let mut head = Ok(None);
            if !matches!(
                command,
                Command::InspectDelivery(..) | Command::ForgetDelivery(..)
            ) {
                self.owner.plan(&mut plan);
                plan.include(&self.receives);
            }
            if class == Class::DELIVER && !matches!(command, Command::Open(..)) {
                plan.include(&history.0)
            }
            match (command, v.operand) {
                (Command::Open(..), Operand::Pair(p, t)) => {
                    self.plan_open(domain, &mut plan)?;
                    p.plan_authority(&mut plan).map_err(reject_pend)?;
                    t.plan_authority(&mut plan).map_err(reject_pend)?;
                }
                (Command::Reserve(_, _, terms), Operand::Role(branch)) => {
                    self.roles.branch.plan_role(&mut plan);
                    branch.plan_authority(&mut plan).map_err(reject_pend)?;
                    if matches!(terms, Terms::Bytes(..) | Terms::Payload(..)) {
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
                    messages.queue.plan(&mut plan);
                    head = (|| {
                        let (_, entry) = self
                            .receives
                            .acquire(|table| table.get(address.key))
                            .map_err(Rejection::from)??;
                        let Destination::Copy(destination) = entry.destination else {
                            return Err(Rejection::Denied);
                        };
                        let (message, publi) = messages
                            .queue
                            .discover_head(messages.id)
                            .map_err(reject_copy)?;
                        if let copy::Payload::Snapshot(p) = publi.payload {
                            p.plan_delivery(&mut plan, destination.wants_bytes())
                                .map_err(reject_copy)?;
                        }
                        Ok(Some(Head {
                            message,
                            payload: publi.payload,
                            producer: publi.producer,
                        }))
                    })();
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
                // Do not disclose destination or head discovery errors to an
                // unauthorised caller. The joint Turn revalidates the effect.
                if let Operand::Queue(source) = v.operand {
                    owner.role_held(held, v.role, class).map_err(reject_cage)?;
                    let messages = self.messages.as_ref().ok_or(Rejection::Unsupported)?;
                    source
                        .resolve(held)
                        .map_err(reject_pend)?
                        .check(messages.id, copy::Rights::PULL)
                        .map_err(reject_copy)?;
                }
                let key = RequestKey {
                    route: route.id().words(),
                    sequence,
                };
                self.apply(
                    held,
                    domain,
                    request.cage,
                    binding,
                    request.call.unit().binding(),
                    key,
                    command,
                    v.role,
                    v.operand,
                    head?,
                )
                .map(Admission::Immediate)
            })
        })?
    }

    fn apply(
        &self,
        held: &mut TurnAccess<'_>,
        domain: Domain,
        cage: crate::basis::cage::CageLocator,
        binding: BindingRef,
        origin: crate::basis::unit::ExecutionBindingId,
        key: RequestKey,
        command: Command,
        role: Role,
        operand: Operand,
        head: Option<Head>,
    ) -> Result<Decision, Rejection> {
        let history = self.history(domain);
        let (owner, class) = self.authority(command);
        owner.role_held(held, role, class).map_err(reject_cage)?;
        if class == Class::RECEIVE && cage != self.owner {
            return Err(Rejection::Denied);
        }
        let decision = match (command, operand) {
            (Command::Open(_, _, address), Operand::Pair(p, t)) => {
                let target = self.live_target(held, domain)?;
                self.open_held(held, domain, key, origin, address.key, p, t, target)?
            }

            (Command::Reserve(_, _, terms), Operand::Role(branch)) => {
                self.roles
                    .branch
                    .role_held(held, branch, Class::BRANCH)
                    .map_err(reject_cage)?;
                self.reserve(held, binding, terms, key)?
            }
            (Command::InspectReceive(_) | Command::ForgetReceive(_) | Command::Cancel(_), _) => {
                self.receipt(held, binding, command)?
            }
            (Command::InspectDelivery(a, k) | Command::ForgetDelivery(a, k), _) => {
                let forget = matches!(command, Command::ForgetDelivery(..));
                history.inspect(held, role, a.key, k, forget)?;
                if forget {
                    Decision::Done
                } else {
                    Decision::Body(Body::new(&[2, 8, 1]))
                }
            }
            (Command::Deliver(_, address, _) | Command::Pull(_, address), _) => {
                let (slot, entry) = held.access(&self.receives).unwrap().get(address.key)?;
                let original = Original {
                    key: address.key,
                    request: key,
                    binding: origin,
                    receive: entry.destination.receive(),
                };
                let exports = history.publish(held, role, original, |held| {
                    match (command, operand, entry.destination) {
                        (
                            Command::Deliver(_, _, action),
                            Operand::Role(source),
                            Destination::Grant(receive, ceiling),
                        ) => {
                            let subject = self.subject.as_ref().ok_or(Rejection::Unsupported)?;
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
                                    role.check_joint_edges(held, source).map_err(reject_pend)?;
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
                                handles: [self.owner.export_installed(held, handle).word(), 0],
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
                                producer,
                            } = head.ok_or(Rejection::Stale)?;
                            let messages = self.messages.as_ref().ok_or(Rejection::Unsupported)?;
                            source
                                .resolve(held)
                                .map_err(reject_pend)?
                                .check(messages.id, copy::Rights::PULL)
                                .map_err(reject_copy)?;
                            let (id, producer) =
                                (messages.identify)(message, producer).ok_or(Rejection::Stale)?;
                            if id == [0, 0] || producer == [0, 0] {
                                return Err(Rejection::Stale);
                            }
                            let mut exports = Exports {
                                message: id,
                                producer,
                                handles: [0; 2],
                            };
                            if !destination.wants_bytes() {
                                self.owner.check_exports(held, 2).map_err(reject_cage)?
                            }
                            messages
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
                held.access(&self.receives).unwrap().publish(
                    slot,
                    address.key,
                    key,
                    origin,
                    exports,
                );
                Decision::Word(1)
            }
            _ => return Err(Rejection::Denied),
        };

        Ok(decision)
    }
}
#[cfg(test)]
#[path = "../../../tests/units/delivery.rs"]
mod tests;
