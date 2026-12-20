//! Prepaid completion positions for original address relations and views.

use limen_treaty::model::NestRange;

use crate::{
    basis::material::grip,
    utils::{
        identity::treaty::{Key, Outcome, Use},
        sync::treaty::{TurnAccess, TurnLock, TurnPlan},
    },
};

use super::{Error, MemoId, SpanId, ViewId};

/// All views of this original address relation have settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MemoRetired {
    pub memo: MemoId,
    pub placement: Option<SpanId>,
    pub range: NestRange,
}

/// Native effects and original/target Cell accesses of this view settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewRetired {
    pub view: ViewId,
    pub observed_revision: u64,
    pub(super) revision: u64,
    pub(super) access: grip::Id,
    // A withdrawn target is either a narrowing in place or a widening
    // with an additional use of the same original Cell. No target and a
    // narrowing both lack a second access, but only one has a successor.
    pub(super) withdrawn: Option<Option<Key<()>>>,
}

impl ViewRetired {
    /// The settled revision may have advanced since the observer attached.
    pub fn revision(self) -> u64 {
        self.revision
    }

    pub fn access(self) -> grip::Id {
        self.access
    }

    pub fn target_revision(self) -> Option<u64> {
        self.withdrawn
            .map(|_| self.revision.checked_add(1).expect("admitted successor"))
    }

    pub fn target_access(self) -> Option<grip::Id> {
        self.withdrawn
            .flatten()
            .map(|key| self.access.cell().access(key))
    }
}

pub type MemoRetirement = Retirement<MemoId, (), MemoRetired>;
pub type ViewRetirement = Retirement<ViewId, u64, ViewRetired>;

native_fixture! {
    #[path = "../../../tests/basis/mapping/retirement.rs"]
    mod verification;
}

/// Original one-shot Protect decision, including its intended revision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtectId {
    pub view: ViewId,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtectOutcome {
    Applied(ProtectId),
    Withdrawn(ProtectId),
}

pub type ProtectCompletion = Retirement<ProtectId, (), ProtectOutcome>;

/// Each terminal value already names its original relation.
pub trait Completion<I> {
    fn original(&self) -> I;
}

impl Completion<MemoId> for MemoRetired {
    fn original(&self) -> MemoId {
        self.memo
    }
}

impl Completion<ViewId> for ViewRetired {
    fn original(&self) -> ViewId {
        self.view
    }
}

impl Completion<ProtectId> for ProtectOutcome {
    fn original(&self) -> ProtectId {
        match *self {
            Self::Applied(id) | Self::Withdrawn(id) => id,
        }
    }
}

type State<I, V, R> = Outcome<(I, V), R>;

/// A single externally owned result position, reserved before closure.
/// The caller can retain a result across reuse of the original object slot.
pub struct Retirement<I, V, R>(TurnLock<State<I, V, R>>);

impl<I: Copy + Eq, V: Copy + Eq, R: Copy + Eq> Retirement<I, V, R> {
    pub const fn new() -> Self {
        Self(TurnLock::new(Outcome::Vacant))
    }

    pub(super) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
        plan.insert(&self.0).expect("original retirement observer");
    }

    fn position<'a>(&'a self, held: &'a mut TurnAccess<'_>) -> &'a mut State<I, V, R> {
        held.access(&self.0).expect("original retirement observer")
    }

    pub(super) fn require_empty(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        if matches!(self.position(held), Outcome::Vacant) {
            Ok(())
        } else {
            Err(Error::Busy)
        }
    }

    pub(super) fn attach(&self, held: &mut TurnAccess<'_>, id: I, version: V) -> Result<(), Error> {
        let state = self.position(held);
        match *state {
            Outcome::Vacant => *state = Outcome::Pending((id, version)),
            Outcome::Pending((original, observed)) if original == id && observed == version => {}
            _ => return Err(Error::Busy),
        }
        Ok(())
    }

    pub(super) fn pending(&self, held: &mut TurnAccess<'_>, id: I) -> Result<V, Error> {
        match *self.position(held) {
            Outcome::Pending((original, version)) if original == id => Ok(version),
            _ => Err(Error::State),
        }
    }

    pub(super) fn complete(&self, held: &mut TurnAccess<'_>, result: R)
    where
        R: Completion<I>,
    {
        let position = self.position(held);
        assert!(
            position
                .pending()
                .is_some_and(|(id, _)| *id == result.original())
        );
        position.resolve(result);
    }

    pub fn observe(&self, id: I) -> Result<Option<R>, Error>
    where
        R: Completion<I>,
    {
        self.0.acquire(|state| match state.use_result() {
            Some(Use::Pending((original, _))) if *original == id => Ok(None),
            Some(Use::Ready(result)) if result.original() == id => Ok(Some(*result)),
            _ => Err(Error::Gone),
        })?
    }

    pub fn acknowledge(&self, result: R) -> Result<(), Error> {
        self.0.acquire(|state| match *state {
            Outcome::Ready(original) if original == result => {
                assert!(state.forget(|_| None));
                Ok(())
            }
            _ => Err(Error::Gone),
        })?
    }
}

impl<I: Copy + Eq, V: Copy + Eq, R: Copy + Eq> Default for Retirement<I, V, R> {
    fn default() -> Self {
        Self::new()
    }
}
