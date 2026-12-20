//! Original native positions and the single edit retained across polls.
use crate::{
    basis::{
        mapping::{Error, ViewId, view::EffectPosition},
        material::grip,
    },
    utils::identity::treaty::Slot,
};

/// A translation stays in its paid position. Acceptance changes only
/// which original request or View names it.
enum Owner {
    Request(grip::Id),
    View(ViewId),
}

struct Effect<T> {
    owner: Owner,
    native: T,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Edit {
    Advancing(Slot),
    Removing(Slot),
}

impl Edit {
    fn slot(self) -> Slot {
        match self {
            Self::Advancing(slot) | Self::Removing(slot) => slot,
        }
    }
}

/// Each actual Custody supplies its own slots and ongoing editing position.
/// Ending a temporary mutable borrow never releases that editing position.
pub struct EffectStorage<T, const N: usize> {
    slots: [Option<Effect<T>>; N],
    editing: Option<Edit>,
}

impl<T, const N: usize> EffectStorage<T, N> {
    pub const fn new() -> Self {
        Self {
            slots: [const { None }; N],
            editing: None,
        }
    }

    pub(crate) fn borrow(&mut self) -> Effects<'_, T> {
        Effects {
            slots: &mut self.slots,
            editing: &mut self.editing,
            prepared: (),
        }
    }

    /// A private preparation survives the call that staged it. Keep its
    /// position with the permanent owner, never in a temporary borrow.
    pub(crate) fn bind(&'static mut self) -> Effects<'static, T, Option<Slot>> {
        Effects {
            slots: &mut self.slots,
            editing: &mut self.editing,
            prepared: None,
        }
    }
}

/// The single device position is part of the tree's own storage.
impl<T> EffectStorage<T, 1> {
    pub(crate) fn original(&self) -> Option<ViewId> {
        self.slots[0].as_ref()?.original()
    }

    pub(crate) fn retained(&self, id: ViewId) -> Result<&T, Error> {
        self.slots[0].as_ref().ok_or(Error::State)?.retained(id)
    }
}

impl<T, const N: usize> Default for EffectStorage<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct Effects<'a, T, Private = ()> {
    slots: &'a mut [Option<Effect<T>>],
    editing: &'a mut Option<Edit>,
    prepared: Private,
}

/// Exclusive borrow of the actual empty position. Dropping it before
/// staging or publication leaves the owner's storage untouched.
pub(crate) struct Vacancy<'a, T, Private = ()> {
    slot: Slot,
    position: &'a mut Option<Effect<T>>,
    prepared: Private,
}

impl<T> Vacancy<'_, T> {
    pub(crate) fn publish(self, view: ViewId, native: T) -> Slot {
        *self.position = Some(Effect {
            owner: Owner::View(view),
            native,
        });
        self.slot
    }
}

impl<T> Vacancy<'_, T, &mut Option<Slot>> {
    pub(crate) fn stage(self, request: grip::Id, native: T) {
        *self.position = Some(Effect {
            owner: Owner::Request(request),
            native,
        });
        *self.prepared = Some(self.slot);
    }
}

/// The request was checked while borrowing this exact private position.
/// A rejected admission ends the borrow. The original owner still owes
/// cancellation, including any work left by a partially completed attempt.
pub(crate) struct Staged<'a, T> {
    effect: &'a mut Effect<T>,
    prepared: &'a mut Option<Slot>,
}

impl<T> Staged<'_, T> {
    pub(crate) fn native(&self) -> &T {
        &self.effect.native
    }

    pub(crate) fn accept(self, view: ViewId) -> Slot {
        self.effect.owner = Owner::View(view);
        self.prepared.take().expect("original position")
    }
}

impl<T> Effect<T> {
    fn original(&self) -> Option<ViewId> {
        match self.owner {
            Owner::View(id) => Some(id),
            Owner::Request(_) => None,
        }
    }

    fn retained(&self, id: ViewId) -> Result<&T, Error> {
        if self.original() == Some(id) {
            Ok(&self.native)
        } else {
            Err(Error::State)
        }
    }
}

impl<T, Private> Effects<'_, T, Private> {
    pub(crate) fn editing(&self) -> Option<EffectPosition> {
        let slot = self.editing.map(Edit::slot)?;
        let view = self.slots[slot.index()]
            .as_ref()
            .and_then(Effect::original)
            .expect("retained edit");
        Some((view, slot))
    }

    pub(crate) fn require_removal(&mut self, ticket @ (_, slot): EffectPosition) {
        assert_eq!(self.editing(), Some(ticket));
        *self.editing = Some(Edit::Removing(slot));
    }

    pub(crate) fn removing(&self, id: ViewId) -> bool {
        matches!(*self.editing, Some(Edit::Removing(_))) && self.editing_view() == Some(id)
    }

    pub(crate) fn vacant(&self) -> Result<Slot, Error> {
        self.slots
            .iter()
            .position(Option::is_none)
            .and_then(Slot::new)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    pub(crate) fn editing_view(&self) -> Option<ViewId> {
        self.editing().map(|(view, _)| view)
    }
}

impl<T> Effects<'_, T> {
    /// An idle device needs no persistent preparation.
    pub(crate) fn vacancy(&mut self) -> Result<Vacancy<'_, T>, Error> {
        let slot = self.vacant()?;
        Ok(Vacancy {
            slot,
            position: &mut self.slots[slot.index()],
            prepared: (),
        })
    }
}

// A failed private cancellation can coexist with withdrawal of a different,
// published View. They share the positions, never the selected slot.
impl<T> Effects<'static, T, Option<Slot>> {
    pub(crate) fn has_preparation(&self) -> bool {
        self.prepared.is_some()
    }

    pub(crate) fn free_effect(&mut self) -> Result<Vacancy<'_, T, &mut Option<Slot>>, Error> {
        if self.has_preparation() || self.is_editing() {
            return Err(Error::Busy);
        }
        let slot = self.vacant()?;
        Ok(Vacancy {
            slot,
            position: &mut self.slots[slot.index()],
            prepared: &mut self.prepared,
        })
    }

    pub(crate) fn staged(&mut self, request: grip::Id) -> Result<Staged<'_, T>, Error> {
        let slot = self.prepared.ok_or(Error::Scope)?;
        let effect = self.slots[slot.index()].as_mut().ok_or(Error::Scope)?;
        if !matches!(effect.owner, Owner::Request(original) if original == request) {
            return Err(Error::Scope);
        }
        Ok(Staged {
            effect,
            prepared: &mut self.prepared,
        })
    }

    /// Cleanup owns the private position until it succeeds. A rejected
    /// step retains the exact request and any native progress already made.
    pub(crate) fn cancel(
        &mut self,
        cleanup: impl FnOnce(&mut T) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let slot = self.prepared.ok_or(Error::State)?;
        let position = &mut self.slots[slot.index()];
        let Some(Effect {
            owner: Owner::Request(_),
            native,
        }) = position
        else {
            return Err(Error::State);
        };
        cleanup(native)?;
        *position = None;
        self.prepared = None;
        Ok(())
    }
}

impl<T, Private> Effects<'_, T, Private> {
    pub(crate) fn retained(&self, (view, slot): EffectPosition) -> Result<&T, Error> {
        self.slots
            .get(slot.index())
            .ok_or(Error::Scope)?
            .as_ref()
            .ok_or(Error::State)?
            .retained(view)
    }

    /// Start or revisit the same edit under its logical owner. A failed
    /// native step retains both its material and its edit in this storage.
    pub(crate) fn begin_edit(&mut self, ticket @ (_, slot): EffectPosition) -> Result<(), Error> {
        if self.editing().is_some_and(|original| original != ticket) {
            return Err(Error::Busy);
        }
        self.retained(ticket)?;
        self.editing.get_or_insert(Edit::Advancing(slot));
        Ok(())
    }

    /// The provider has exclusive custody. No native reference can outlive
    /// this borrow, and no error path has to return a moved payload.
    pub(crate) fn editing_mut(&mut self, ticket @ (_, slot): EffectPosition) -> &mut T {
        assert_eq!(self.editing(), Some(ticket));
        let Some(Effect {
            owner: Owner::View(_),
            native,
        }) = &mut self.slots[slot.index()]
        else {
            unreachable!("original native edit");
        };
        native
    }

    /// Called only after the actual owner's native edit has finished and the
    /// corresponding logical revision has been jointly acknowledged.
    pub(crate) fn complete_edit(&mut self, ticket @ (_, slot): EffectPosition) {
        assert_eq!(self.editing(), Some(ticket));
        assert_eq!(*self.editing, Some(Edit::Advancing(slot)));
        *self.editing = None;
    }

    /// Logical settlement has already consumed the original physical accesses
    /// and registrations. The original material can now leave this slot.
    pub(crate) fn settle(&mut self, ticket @ (_, slot): EffectPosition) {
        assert_eq!(self.editing(), Some(ticket));
        self.slots[slot.index()] = None;
        *self.editing = None;
    }
}
