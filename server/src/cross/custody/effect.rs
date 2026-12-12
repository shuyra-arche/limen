//! Prepaid effect positions and exact linear handoff for one native owner.
use crate::{
    basis::{
        nest::{Error, ViewId},
        pend::UseTarget,
    },
    utils::identity::treaty::Slot,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct EffectTicket {
    pub(crate) slot: Slot,
    pub(crate) projection: ViewId,
}

pub(crate) enum EffectSlot<T> {
    Vacant,
    Prepared { request: UseTarget },
    Accepted { projection: ViewId, native: T },
    Leased { ticket: EffectTicket },
}

/// A reservation refers to the caller's existing preparation identity. It does
/// not authorize publication without the original Cell and Nest joint commit.
pub(crate) struct PreparedEffect {
    slot: Slot,
    request: UseTarget,
}

impl PreparedEffect {
    pub(crate) fn slot(&self) -> Slot {
        self.slot
    }
}

/// The unique payload removed from its original slot for one native step.
#[must_use]
pub(crate) struct EffectLease<T> {
    ticket: EffectTicket,
    native: T,
}

impl<T> EffectLease<T> {
    pub(crate) fn ticket(&self) -> EffectTicket {
        self.ticket
    }
    pub(crate) fn native(&self) -> &T {
        &self.native
    }
    pub(crate) fn native_mut(&mut self) -> &mut T {
        &mut self.native
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Edit {
    Advancing(EffectTicket),
    Removing(EffectTicket),
}

impl Edit {
    fn ticket(self) -> EffectTicket {
        match self {
            Self::Advancing(ticket) | Self::Removing(ticket) => ticket,
        }
    }
}

/// Each actual Custody supplies its own slots and ongoing editing position.
/// Returning a leased Pending value never releases that editing position.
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

pub(crate) struct Effects<'a, T> {
    slots: &'a mut [EffectSlot<T>],
    editing: &'a mut Option<Edit>,
}

impl<T> EffectSlot<T> {
    pub(crate) fn original(&self) -> Option<ViewId> {
        match self {
            Self::Accepted { projection, .. } => Some(*projection),
            Self::Leased { ticket } => Some(ticket.projection),
            _ => None,
        }
    }

    pub(crate) fn retained(&self, id: ViewId) -> Result<&T, Error> {
        match self {
            Self::Accepted { projection, native } if *projection == id => Ok(native),
            _ => Err(Error::State),
        }
    }
}

impl<T> Effects<'_, T> {
    pub(crate) fn editing(&self) -> Option<EffectTicket> {
        self.editing.map(Edit::ticket)
    }

    pub(crate) fn require_removal(&mut self, ticket: EffectTicket) {
        assert_eq!(self.editing(), Some(ticket));
        *self.editing = Some(Edit::Removing(ticket));
    }

    pub(crate) fn removing(&self, id: ViewId) -> bool {
        matches!(*self.editing, Some(Edit::Removing(ticket)) if ticket.projection == id)
    }

    pub(crate) fn vacant(&self) -> Result<Slot, Error> {
        self.slots
            .iter()
            .position(|slot| matches!(slot, EffectSlot::Vacant))
            .and_then(Slot::new)
            .ok_or(Error::Capacity)
    }

    pub(crate) fn prepare(&mut self, request: UseTarget) -> Result<PreparedEffect, Error> {
        let slot = self.vacant()?;
        self.slots[slot.index()] = EffectSlot::Prepared { request };
        Ok(PreparedEffect { slot, request })
    }

    pub(crate) fn cancel(&mut self, prepared: PreparedEffect) {
        let original = &mut self.slots[prepared.slot.index()];
        assert!(
            matches!(original, EffectSlot::Prepared { request } if *request == prepared.request)
        );
        *original = EffectSlot::Vacant;
    }

    pub(crate) fn publish(&mut self, prepared: PreparedEffect, projection: ViewId, native: T) {
        let original = &mut self.slots[prepared.slot.index()];
        assert!(
            matches!(original, EffectSlot::Prepared { request } if *request == prepared.request)
        );
        *original = EffectSlot::Accepted { projection, native };
    }

    pub(crate) fn retained(&self, ticket: EffectTicket) -> Result<&T, Error> {
        self.slots
            .get(ticket.slot.index())
            .ok_or(Error::Scope)?
            .retained(ticket.projection)
    }

    pub(crate) fn lease(&mut self, ticket: EffectTicket) -> Result<EffectLease<T>, Error> {
        if self.editing().is_some_and(|original| original != ticket) {
            return Err(Error::Busy);
        }
        self.retained(ticket)?;
        let original = core::mem::replace(
            &mut self.slots[ticket.slot.index()],
            EffectSlot::Leased { ticket },
        );
        let EffectSlot::Accepted { native, .. } = original else {
            unreachable!("validated effect")
        };
        self.editing.get_or_insert(Edit::Advancing(ticket));
        Ok(EffectLease { ticket, native })
    }

    pub(crate) fn return_lease(&mut self, lease: EffectLease<T>) {
        let original = &mut self.slots[lease.ticket.slot.index()];
        assert!(matches!(original, EffectSlot::Leased { ticket } if *ticket == lease.ticket));
        assert_eq!(self.editing.map(Edit::ticket), Some(lease.ticket));
        *original = EffectSlot::Accepted {
            projection: lease.ticket.projection,
            native: lease.native,
        };
    }

    /// Called only after the actual owner's native edit has finished and the
    /// corresponding logical revision has been jointly acknowledged.
    pub(crate) fn complete_edit(&mut self, ticket: EffectTicket) {
        self.retained(ticket)
            .expect("returned completed native effect");
        assert_eq!(*self.editing, Some(Edit::Advancing(ticket)));
        *self.editing = None;
    }

    /// Logical settlement has already consumed the original physical accesses
    /// and registrations. The sole leased payload can now leave this slot.
    pub(crate) fn settle(&mut self, lease: EffectLease<T>) {
        let original = &mut self.slots[lease.ticket.slot.index()];
        assert!(matches!(original, EffectSlot::Leased { ticket } if *ticket == lease.ticket));
        assert_eq!(self.editing.map(Edit::ticket), Some(lease.ticket));
        *original = EffectSlot::Vacant;
        *self.editing = None;
    }
}
