//! Original native positions and the single edit retained across polls.
use crate::{
    basis::{
        mapping::{Error, ViewId, view::EffectPosition},
        material::grip,
    },
    utils::identity::treaty::{Outcome, Slot},
};

// A prepared request is private. Once accepted, the same position
// holds the exact View and its native material until settlement.
type EffectSlot<T> = Outcome<(grip::Id, T), (ViewId, T)>;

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
    slots: [EffectSlot<T>; N],
    editing: Option<Edit>,
}

impl<T, const N: usize> EffectStorage<T, N> {
    pub const fn new() -> Self {
        Self {
            slots: [const { EffectSlot::Vacant }; N],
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

    pub(crate) fn only(&self) -> &EffectSlot<T> {
        assert_eq!(N, 1);
        &self.slots[0]
    }
}

impl<T, const N: usize> Default for EffectStorage<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) struct Effects<'a, T, Private = ()> {
    slots: &'a mut [EffectSlot<T>],
    editing: &'a mut Option<Edit>,
    prepared: Private,
}

impl<T> EffectSlot<T> {
    pub(crate) fn original(&self) -> Option<ViewId> {
        self.ready().map(|(view, _)| *view)
    }

    pub(crate) fn retained(&self, id: ViewId) -> Result<&T, Error> {
        match self.ready() {
            Some((view, native)) if *view == id => Ok(native),
            _ => Err(Error::State),
        }
    }
}

impl<T, Private> Effects<'_, T, Private> {
    pub(crate) fn editing(&self) -> Option<EffectPosition> {
        let slot = self.editing.map(Edit::slot)?;
        let view = self.slots[slot.index()].original().expect("retained edit");
        Some((view, slot))
    }

    pub(crate) fn require_removal(&mut self, ticket @ (_, slot): EffectPosition) {
        assert_eq!(self.editing(), Some(ticket));
        *self.editing = Some(Edit::Removing(slot));
    }

    pub(crate) fn removing(&self, id: ViewId) -> bool {
        matches!(*self.editing, Some(Edit::Removing(slot)) if self.slots[slot.index()].original() == Some(id))
    }

    pub(crate) fn vacant(&self) -> Result<Slot, Error> {
        self.slots
            .iter()
            .position(|slot| matches!(slot, EffectSlot::Vacant))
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

// A failed private cancellation can coexist with withdrawal of a different,
// published View. They share the positions, never the selected slot.
impl<T> Effects<'static, T, Option<Slot>> {
    pub(crate) fn has_preparation(&self) -> bool {
        self.prepared.is_some()
    }

    pub(crate) fn free_effect(&self) -> Result<Slot, Error> {
        if self.has_preparation() || self.is_editing() {
            return Err(Error::Busy);
        }
        self.vacant()
    }

    /// The owner checks capacity before native preparation and keeps its
    /// exclusive borrow. A failed preparation never occupies this position.
    pub(crate) fn stage(&mut self, slot: Slot, request: grip::Id, native: T) {
        let position = &mut self.slots[slot.index()];
        assert!(self.prepared.is_none());
        assert!(matches!(position, EffectSlot::Vacant));
        *position = EffectSlot::Pending((request, native));
        self.prepared = Some(slot);
    }

    pub(crate) fn staged(&self, request: grip::Id) -> Result<&T, Error> {
        let slot = self.prepared.ok_or(Error::Scope)?;
        match self.slots[slot.index()].pending() {
            Some((original, native)) if *original == request => Ok(native),
            _ => Err(Error::Scope),
        }
    }

    /// Cleanup owns the private position until it succeeds. A rejected
    /// step retains the exact request and any native progress already made.
    pub(crate) fn cancel(
        &mut self,
        cleanup: impl FnOnce(&mut T) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let slot = self.prepared.ok_or(Error::State)?;
        let position = &mut self.slots[slot.index()];
        let EffectSlot::Pending((_, native)) = position else {
            return Err(Error::State);
        };
        cleanup(native)?;
        *position = EffectSlot::Vacant;
        self.prepared = None;
        Ok(())
    }

    pub(crate) fn accept(&mut self, request: grip::Id, view: ViewId) -> Slot {
        let slot = self.prepared.expect("private native preparation");
        let position = &mut self.slots[slot.index()];
        assert!(
            position
                .pending()
                .is_some_and(|(original, _)| *original == request)
        );
        let EffectSlot::Pending((_, native)) = core::mem::replace(position, EffectSlot::Vacant)
        else {
            unreachable!("checked private preparation");
        };
        *position = EffectSlot::Ready((view, native));
        self.prepared = None;
        slot
    }
}

impl<T, Private> Effects<'_, T, Private> {
    /// An idle device publishes its first native material directly in the
    /// same joint operation that accepts the physical and logical inputs.
    pub(crate) fn publish(&mut self, slot: Slot, view: ViewId, native: T) -> Slot {
        let position = &mut self.slots[slot.index()];
        assert!(matches!(position, EffectSlot::Vacant));
        *position = EffectSlot::Ready((view, native));
        slot
    }

    pub(crate) fn retained(&self, (view, slot): EffectPosition) -> Result<&T, Error> {
        self.slots
            .get(slot.index())
            .ok_or(Error::Scope)?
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
        let EffectSlot::Ready((_, native)) = &mut self.slots[slot.index()] else {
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
        self.slots[slot.index()] = EffectSlot::Vacant;
        *self.editing = None;
    }
}
