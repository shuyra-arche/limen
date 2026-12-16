//! Translate borrowed wire templates into the bounded provider's owned terms.
use crate::basis::{cage::GrantModes, pend::role};
use limen_treaty::{
    model::Handle,
    units::{
        RegisterError as Error,
        delivery::{
            self, Address, Call, Identity, Limit, Mode, RequestKey, Spec, Target, Template,
        },
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Terms {
    Open(u64, RequestKey),
    Grant(Identity, GrantModes, role::Limit),
    Bytes(Identity, usize),
    Payload(Identity, usize),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Action {
    Share,
    Transfer,
    Derive(role::Limit),
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Command {
    Open(Handle, Handle, Address),
    Reserve(Handle, Handle, Terms),
    Deliver(Handle, Address, Action),
    Pull(Handle, Address),
    Cancel(Address),
    InspectReceive(Address),
    ForgetReceive(Address),
    InspectDelivery(Address, RequestKey),
    ForgetDelivery(Address, RequestKey),
}
fn role(limit: Limit) -> Result<role::Limit, Error> {
    let Limit::Role {
        namespace,
        kind,
        distribution,
    } = limit
    else {
        return Err(Error::Unsupported);
    };
    let class = role::Class::new(namespace as u16, kind as u16).ok_or(Error::Unsupported)?;
    role::Limit::new(class, distribution as u8).ok_or(Error::Invalid)
}
impl Command {
    pub(super) fn authority(self) -> Handle {
        match self {
            Self::Reserve(h, ..) => h,
            Self::Open(_, _, a)
            | Self::Deliver(_, a, _)
            | Self::Pull(_, a)
            | Self::Cancel(a)
            | Self::InspectReceive(a)
            | Self::ForgetReceive(a)
            | Self::InspectDelivery(a, _)
            | Self::ForgetDelivery(a, _) => a.authority,
        }
    }
    pub(crate) fn capture(contract: u64, words: &[u64]) -> Result<Self, Error> {
        Ok(match Call::capture(contract, words)? {
            Call::Open(p, t, 1, a) => Self::Open(p, t, a),
            Call::Open(..) => return Err(Error::Unsupported),
            Call::Reserve(h, b, spec) => Self::Reserve(
                h,
                b,
                match spec {
                    Spec::Grant {
                        modes,
                        template:
                            Template {
                                target: Target::Exact(id),
                                limit,
                            },
                    } => Terms::Grant(
                        id,
                        GrantModes::from_bits(modes).ok_or(Error::Invalid)?,
                        role(limit)?,
                    ),
                    Spec::Initial(i)
                        if matches!(i.contract, delivery::CAGE | delivery::COPY)
                            && i.version == 1 << 16
                            && i.operation == delivery::OPEN
                            && i.count == 2 =>
                    {
                        let expected =
                            [4, 11]
                                .into_iter()
                                .enumerate()
                                .map(|(index, kind)| Template {
                                    target: Target::Produced(index as u64),
                                    limit: Limit::Role {
                                        namespace: 0x1000,
                                        kind,
                                        distribution: 0,
                                    },
                                });
                        if !i.templates().eq(expected) {
                            return Err(Error::Unsupported);
                        }
                        Terms::Open(i.contract, i.request)
                    }
                    Spec::Bytes(id, max) => {
                        Terms::Bytes(id, usize::try_from(max).map_err(|_| Error::Invalid)?)
                    }
                    Spec::Payload(id, max) => {
                        Terms::Payload(id, usize::try_from(max).map_err(|_| Error::Invalid)?)
                    }
                    _ => return Err(Error::Unsupported),
                },
            ),
            Call::Deliver(h, a, m) => Self::Deliver(
                h,
                a,
                match m {
                    Mode::Share => Action::Share,
                    Mode::Transfer => Action::Transfer,
                    Mode::Derive(limit) => Action::Derive(role(limit)?),
                },
            ),
            Call::Pull(h, a) => Self::Pull(h, a),
            Call::Cancel(a) => Self::Cancel(a),
            Call::InspectReceive(a) => Self::InspectReceive(a),
            Call::ForgetReceive(a) => Self::ForgetReceive(a),
            Call::InspectDelivery(a, key) => Self::InspectDelivery(a, key),
            Call::ForgetDelivery(a, key) => Self::ForgetDelivery(a, key),
        })
    }
    pub(crate) fn register(
        contract: u64,
        request: &limen_treaty::routing::Request,
    ) -> Result<Self, Error> {
        let (op, [a, b, c]) = request.register().map_err(|_| Error::Invalid)?;
        match (contract, op.get()) {
            (delivery::CAGE, 3 | 7) if c == 0 => Self::capture(contract, &[op.get(), 0, a, b]),
            (delivery::CAGE, 3 | 7) => Err(Error::Invalid),
            (delivery::COPY, 5) => Self::capture(contract, &[5, 0, a, b, c]),
            _ => Err(Error::Unsupported),
        }
    }
}
