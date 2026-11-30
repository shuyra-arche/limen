//! A local receiver retains a typed authorization without owning its record.

use core::any::Any;

use super::*;

/// Only resident Pend roots implement this interface. Release uses the
/// existing root ledger under its Turn and never dispatches to a resource.
trait LocalRootRecord: Any + Sync {
    fn plan_release(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn consume(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<(), Error>;
}

impl<Permit: Copy + Send> LocalRootRecord for RootSlot<Permit> {
    fn plan_release(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
    }

    fn consume(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<(), Error> {
        held.access(&self.0)
            .ok_or(Error::Protection)?
            .record
            .root
            .get_mut(generation)?
            .consume()?;
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct LocalAuthority {
    root: &'static dyn LocalRootRecord,
    generation: Generation,
    depth: u8,
}

impl PartialEq for LocalAuthority {
    fn eq(&self, other: &Self) -> bool {
        ptr::addr_eq(self.root, other.root) && self.generation == other.generation
    }
}

impl Eq for LocalAuthority {}

impl LocalAuthority {
    fn typed<Permit: Copy>(self) -> Option<Authority<Permit>> {
        let root: &'static dyn Any = self.root;
        Some(Authority {
            position: root.downcast_ref()?,
            generation: self.generation,
            depth: self.depth,
        })
    }
}

struct Position {
    generation: Option<Generation>,
    authority: Option<LocalAuthority>,
}

pub(in crate::basis::pend) struct LocalReceiver(TurnLock<Position>);

impl LocalReceiver {
    pub(in crate::basis::pend) const fn new() -> Self {
        Self(TurnLock::new(Position {
            generation: None,
            authority: None,
        }))
    }

    pub(in crate::basis::pend) fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.0);
    }

    pub(super) fn next_holding(&self, held: &mut TurnAccess<'_>) -> Result<Generation, Error> {
        let position = held.access(&self.0).ok_or(Error::Protection)?;
        if position.authority.is_some() {
            return Err(Error::Installed);
        }
        Generation::next(position.generation).ok_or(Error::Exhausted)
    }

    pub(super) fn install<Permit: Copy + Send>(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
        authority: Authority<Permit>,
    ) -> RootHolding<Permit> {
        let position = held.access(&self.0).expect("preflighted local receiver");
        position.generation = Some(generation);
        position.authority = Some(LocalAuthority {
            root: authority.position,
            generation: authority.generation,
            depth: authority.depth,
        });
        RootHolding(RootRef {
            slot: HoldingSlot::Local(self),
            generation,
            authority,
        })
    }

    fn authority(
        self: &'static Self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<LocalAuthority, Error> {
        let position = held.access(&self.0).ok_or(Error::Protection)?;
        if position.generation != Some(generation) {
            return Err(Error::Receiver);
        }
        position.authority.ok_or(Error::Exhausted)
    }

    pub(super) fn check<Permit: Copy>(
        &'static self,
        held: &mut TurnAccess<'_>,
        holding: RootRef<Permit>,
    ) -> Result<(), Error> {
        if self.authority(held, holding.generation)?.typed() != Some(holding.authority) {
            return Err(Error::Exhausted);
        }
        Ok(())
    }

    pub(super) fn clear(&self, held: &mut TurnAccess<'_>) {
        held.access(&self.0)
            .expect("checked local holding")
            .authority = None;
    }
}

#[derive(Clone, Copy)]
pub(in crate::basis::pend) struct LocalHolding {
    receiver: &'static LocalReceiver,
    generation: Generation,
    authority: LocalAuthority,
}

impl PartialEq for LocalHolding {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.receiver, other.receiver)
            && self.generation == other.generation
            && self.authority == other.authority
    }
}

impl Eq for LocalHolding {}

impl LocalHolding {
    pub(in crate::basis::pend) fn from_typed<Permit: Copy + Send>(
        holding: RootHolding<Permit>,
    ) -> Self {
        let HoldingSlot::Local(receiver) = holding.0.slot else {
            unreachable!("local space publishes only its own receiver");
        };
        let original = holding.0.authority;
        Self {
            receiver,
            generation: holding.0.generation,
            authority: LocalAuthority {
                root: original.position,
                generation: original.generation,
                depth: original.depth,
            },
        }
    }

    pub(in crate::basis::pend) fn typed<Permit: Copy>(self) -> Option<RootHolding<Permit>> {
        Some(RootHolding(RootRef {
            slot: HoldingSlot::Local(self.receiver),
            generation: self.generation,
            authority: self.authority.typed()?,
        }))
    }

    pub(in crate::basis::pend) fn plan_release(self, plan: &mut TurnPlan<'_, '_>) {
        self.receiver.plan(plan);
        self.authority.root.plan_release(plan);
    }

    pub(in crate::basis::pend) fn release(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if self.receiver.authority(held, self.generation)? != self.authority {
            return Err(Error::Receiver);
        }
        self.authority
            .root
            .consume(held, self.authority.generation)?;
        self.receiver.clear(held);
        Ok(())
    }
}
