//! Non-authorizing observations issued by the two independent owners.
use crate::utils::identity::treaty::{Generation, Key, Location, Slot};
use core::{fmt, marker::PhantomData, ptr};

/// Erased equality evidence is enough after the original position retires.
/// Never use the numeric address as a locator.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Id<const ISSUER: bool> {
    pub(super) slot: usize,
    pub(super) generation: Generation,
}
pub type IssueId = Id<true>;
pub type ReceiveId = Id<false>;

impl<const ISSUER: bool> fmt::Debug for Id<ISSUER> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(if ISSUER { "IssueId" } else { "ReceiveId" })
            .field("slot", &self.slot)
            .field("generation", &self.generation)
            .finish()
    }
}

impl<const ISSUER: bool> Id<ISSUER> {
    pub(super) fn at<S>(position: &'static S, generation: Generation) -> Self {
        Self {
            slot: ptr::from_ref(position).addr(),
            generation,
        }
    }
}

/// Both records point to a real permanent position. Only the receiver
/// exports its member for checking the order before acquiring any target.
#[derive(Clone, Copy)]
pub struct Issued<P, M = ()> {
    pub(super) position: P,
    pub(super) member: M,
}

impl<S, M> Issued<Location<S>, M> {
    pub(super) fn at(storage: &'static S, generation: Generation, member: M) -> Self {
        Self {
            position: Location {
                storage,
                generation,
            },
            member,
        }
    }
}

/// The issuer's generation fixes all the terms. A role is its ordered
/// position in that exact group. Two identical permits can have different roles.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Member<P>(Key<usize>, PhantomData<P>);

impl<P> Member<P> {
    pub(super) fn new(issue: IssueId, index: usize) -> Self {
        let slot = Slot::new(index).expect("checked group member");
        Self(Key::new(issue.slot, slot, issue.generation), PhantomData)
    }

    pub(super) fn issue(&self) -> IssueId {
        IssueId {
            slot: self.0.scope(),
            generation: self.0.generation(),
        }
    }

    pub(super) fn index(&self) -> usize {
        self.0.slot().index()
    }
}
