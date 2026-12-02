//! Prepaid Context–source relationships, protected by the original Nest Turn.

use super::{ContextId, Error};
use crate::{
    basis::{
        nest::{AssociationId, State},
        pend::Registration,
    },
    metal::identity::treaty::Slot,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum Stage {
    Attached,
    Closing,
}

#[derive(Clone, Copy)]
pub(super) struct Association {
    pub(super) id: AssociationId,
    pub(super) stage: Stage,
    pub(super) grant: Option<Registration>,
    previous: Option<Slot>,
    next: Option<Slot>,
}

#[derive(Clone, Copy)]
enum Entry {
    Vacant(Option<Slot>),
    Retained(Association),
}

/// Space for the actual maximum simultaneous source relationships of a Nest.
pub struct AssociationStorage<const N: usize>([Entry; N]);

impl<const N: usize> AssociationStorage<N> {
    pub const fn new() -> Self {
        Self([Entry::Vacant(None); N])
    }
}

impl<const N: usize> Default for AssociationStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

pub(in crate::basis::nest) struct Associations {
    records: &'static mut [Entry],
    vacant: Option<Slot>,
}

impl Associations {
    pub(in crate::basis::nest) fn new<const N: usize>(
        storage: &'static mut AssociationStorage<N>,
    ) -> Result<Self, Error> {
        let mut vacant = None;
        for (index, entry) in storage.0.iter_mut().enumerate().rev() {
            *entry = Entry::Vacant(vacant);
            vacant = Some(Slot::new(index).ok_or(Error::Capacity)?);
        }
        Ok(Self {
            records: &mut storage.0,
            vacant,
        })
    }

    fn original(&self, slot: Slot) -> &Association {
        let Entry::Retained(original) = &self.records[slot.index()] else {
            unreachable!("linked original association");
        };
        original
    }

    fn original_mut(&mut self, slot: Slot) -> &mut Association {
        let Entry::Retained(original) = &mut self.records[slot.index()] else {
            unreachable!("linked original association");
        };
        original
    }
}

impl State {
    pub(super) fn context_associations(
        &mut self,
        id: ContextId,
    ) -> Result<impl Iterator<Item = (Slot, &Association)>, Error> {
        let mut cursor = self.context_record(id)?.association_head;
        let associations = &self.associations;
        Ok(core::iter::from_fn(move || {
            let slot = cursor?;
            let original = associations.original(slot);
            cursor = original.next;
            Some((slot, original))
        }))
    }

    pub(super) fn association(&mut self, id: AssociationId) -> Result<Association, Error> {
        self.context_associations(id.context())?
            .find_map(|(_, original)| (original.id == id).then_some(*original))
            .ok_or(Error::Gone)
    }

    pub(in crate::basis::nest) fn prepare_association(&self) -> Result<Slot, Error> {
        self.associations.vacant.ok_or(Error::Capacity)
    }

    pub(super) fn attach_association(
        &mut self,
        slot: Slot,
        id: AssociationId,
        grant: Option<Registration>,
    ) {
        assert_eq!(self.associations.vacant, Some(slot));
        let context = self.context_record(id.context()).expect("original Context");
        let next = context.association_head.replace(slot);
        context.associations += 1;
        let Entry::Vacant(vacant) = self.associations.records[slot.index()] else {
            unreachable!("preflighted association slot");
        };
        self.associations.vacant = vacant;
        self.associations.records[slot.index()] = Entry::Retained(Association {
            id,
            stage: Stage::Attached,
            grant,
            previous: None,
            next,
        });
        if let Some(next) = next {
            self.associations.original_mut(next).previous = Some(slot);
        }
    }

    pub(super) fn close_association(&mut self, slot: Slot) {
        self.associations.original_mut(slot).stage = Stage::Closing;
    }

    pub(super) fn close_context_associations(&mut self, context: ContextId) -> Result<(), Error> {
        let mut cursor = self.context_record(context)?.association_head;
        while let Some(slot) = cursor {
            let original = self.associations.original_mut(slot);
            original.stage = Stage::Closing;
            cursor = original.next;
        }
        Ok(())
    }

    pub(super) fn association_position(&mut self, id: AssociationId) -> Result<Slot, Error> {
        self.context_associations(id.context())?
            .find_map(|(slot, original)| (original.id == id).then_some(slot))
            .ok_or(Error::Gone)
    }

    pub(super) fn detach_association(&mut self, slot: Slot, id: AssociationId) {
        let original = *self.associations.original(slot);
        assert_eq!(original.id, id);
        let context = self.context_record(id.context()).expect("original Context");
        context.associations -= 1;
        if original.previous.is_none() {
            assert_eq!(context.association_head, Some(slot));
            context.association_head = original.next;
        }
        if let Some(previous) = original.previous {
            self.associations.original_mut(previous).next = original.next;
        }
        if let Some(next) = original.next {
            self.associations.original_mut(next).previous = original.previous;
        }
        self.associations.records[slot.index()] = Entry::Vacant(self.associations.vacant);
        self.associations.vacant = Some(slot);
    }
}

use super::super::{Qualification, RequesterSlotId};
use crate::metal::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};
use core::{
    num::NonZeroUsize,
    ptr,
    sync::atomic::{AtomicBool, Ordering},
};

/// Original prepaid source position supplied by the native execution owner.
/// The owner assigns this permanent slot to the original local controller.
pub struct ProcessorSource {
    qualification: &'static Qualification,
    generation: TurnLock<Option<Generation>>,
    occupied: AtomicBool,
}

#[derive(Clone, Copy)]
pub(in crate::basis::nest) struct SourceUse {
    pub(in crate::basis::nest) id: AssociationId,
    pub(in crate::basis::nest) source: &'static ProcessorSource,
}

impl ProcessorSource {
    pub const fn new(qualification: &'static Qualification) -> Self {
        Self {
            qualification,
            generation: TurnLock::new(None),
            occupied: AtomicBool::new(false),
        }
    }

    pub fn qualification(&self) -> &'static Qualification {
        self.qualification
    }

    pub(in crate::basis::nest) fn plan(
        &'static self,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        self.qualification.plan(plan)?;
        plan.insert(&self.generation).map_err(|_| Error::Capacity)?;
        Ok(())
    }

    pub(in crate::basis::nest) fn prepare(
        &'static self,
        held: &mut TurnAccess<'_>,
        context: ContextId,
    ) -> Result<SourceUse, Error> {
        self.qualification.check_open(held)?;
        if self.occupied.load(Ordering::Acquire) {
            return Err(Error::Busy);
        }
        let generation = Generation::next(
            *held
                .access(&self.generation)
                .expect("original processor slot"),
        )
        .ok_or(Error::Exhausted)?;
        Ok(SourceUse {
            source: self,
            id: AssociationId {
                context,
                source: RequesterSlotId {
                    qualification: self.qualification.id(),
                    slot: NonZeroUsize::new(ptr::from_ref(self).addr())
                        .expect("permanent processor slot"),
                },
                generation,
            },
        })
    }
}

impl SourceUse {
    pub(in crate::basis::nest) fn publish(self, held: &mut TurnAccess<'_>) {
        *held
            .access(&self.source.generation)
            .expect("preflighted processor slot") = Some(self.id.generation);
        assert!(!self.source.occupied.swap(true, Ordering::Release));
    }

    pub(super) fn release(self) {
        assert!(self.source.occupied.swap(false, Ordering::Release));
    }
}
