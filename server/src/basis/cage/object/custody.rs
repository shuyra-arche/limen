//! Original object material and its prepaid return position.
use super::{CageLocator, CageOwner, Error, Published, ReturnedObject};
use crate::{
    basis::pend::{PendPool, RecordCursor, RecordDiscovery, Root, RootRef},
    metal::sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

enum Custody<T> {
    Vacant,
    Resident(RootRef, T),
    Returned(RootRef, Option<T>),
}

pub struct ObjectSlot<T> {
    origin: Root,
    custody: TurnLock<Custody<T>>,
}

impl<T> ObjectSlot<T> {
    pub const fn with_roots<const N: usize>(
        roots: &'static mut super::super::ObjectRoots<N>,
    ) -> Self {
        Self {
            origin: Root::supplied(roots),
            custody: TurnLock::new(Custody::Vacant),
        }
    }

    pub const fn new() -> Self {
        Self {
            origin: Root::new(),
            custody: TurnLock::new(Custody::Vacant),
        }
    }
}
impl<T> Default for ObjectSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) trait ReturnCustody: Sync {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn detach(&'static self, held: &mut TurnAccess<'_>, origin: RootRef) -> Result<(), Error>;
}

impl<T: Send> ReturnCustody for ObjectSlot<T> {
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.custody);
    }
    fn detach(&'static self, held: &mut TurnAccess<'_>, origin: RootRef) -> Result<(), Error> {
        let s = held.access(&self.custody).ok_or(Error::Protection)?;
        if !matches!(s, Custody::Resident(key, _) if *key == origin) {
            return Err(Error::Gone);
        }
        let Custody::Resident(_, value) = core::mem::replace(s, Custody::Vacant) else {
            unreachable!()
        };
        *s = Custody::Returned(origin, Some(value));
        Ok(())
    }
}

impl<T: Send + 'static> ObjectSlot<T> {
    #[cfg(limen_target)]
    pub(in crate::basis) fn plan_resident(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
    }

    pub(in crate::basis) fn resident_at<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
        key: RootRef,
    ) -> Result<&'a T, Error> {
        self.resident_mut_at(held, key).map(|value| &*value)
    }

    // An issuer can finish already accepted obligations after the
    // directory detaches its authority. This is not resident admission.
    #[cfg(limen_target)]
    pub(in crate::basis) fn retained_mut_at<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
        key: RootRef,
    ) -> Result<&'a mut T, Error> {
        match held.access(&self.custody).ok_or(Error::Protection)? {
            Custody::Resident(origin, value) | Custody::Returned(origin, Some(value))
                if *origin == key =>
            {
                Ok(value)
            }
            _ => Err(Error::Gone),
        }
    }

    pub(in crate::basis) fn resident_mut_at<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
        key: RootRef,
    ) -> Result<&'a mut T, Error> {
        match held.access(&self.custody).ok_or(Error::Protection)? {
            Custody::Resident(origin, value) if *origin == key => Ok(value),
            _ => Err(Error::Gone),
        }
    }
}

impl<T: Send + 'static> Published<T> {
    pub(in crate::basis) fn plan_custody(&self, plan: &mut TurnPlan<'_, '_>) {
        self.slot.plan(plan);
    }

    pub(in crate::basis) fn resident<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a T, Error> {
        self.slot.resident_at(held, self.origin)
    }

    /// Edit only the domain object in the exact protected resident custody.
    /// The directory and Root remain owned by Cage and Pend.
    pub(in crate::basis) fn update_resident<R>(
        &self,
        held: &mut TurnAccess<'_>,
        update: impl FnOnce(&mut T) -> R,
    ) -> Result<R, Error> {
        self.slot.resident_mut_at(held, self.origin).map(update)
    }
}

impl<T: Send + 'static> ReturnedObject<T> {
    /// Recover the original publication's pooled roots after custody was
    /// returned. The exact Origin remains qualified by this return receipt.
    pub fn discover_root<P: Copy + Send + Sync>(
        &self,
        supply: &'static PendPool<P>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<P>, Error> {
        Ok(supply.discover_root(self.origin, cursor, budget)?)
    }

    pub fn take(&self) -> Result<T, Error> {
        self.slot.custody.acquire(|s| match s {
            Custody::Returned(key, value) if *key == self.origin => value.take().ok_or(Error::Gone),
            _ => Err(Error::Gone),
        })?
    }
}

impl<T> ObjectSlot<T> {
    pub fn returned(&'static self) -> Result<Option<ReturnedObject<T>>, Error> {
        Ok(self.custody.acquire(|state| match state {
            Custody::Returned(origin, _) => Some(ReturnedObject {
                slot: self,
                origin: *origin,
            }),
            _ => None,
        })?)
    }

    #[cfg(limen_target)]
    pub(in crate::basis) fn take_returned_if(
        &'static self,
        original: RootRef,
        ready: impl FnOnce(&T) -> bool,
    ) -> Result<(ReturnedObject<T>, Option<T>), Error> {
        self.custody.acquire(|state| {
            let Custody::Returned(origin, value) = state else {
                return Err(Error::Pending);
            };
            if *origin != original {
                return Err(Error::Gone);
            }
            if value.as_ref().is_some_and(|value| !ready(value)) {
                return Err(Error::Pending);
            }
            Ok((
                ReturnedObject {
                    slot: self,
                    origin: original,
                },
                value.take(),
            ))
        })?
    }

    pub(super) fn is_returned(&self, origin: RootRef) -> Result<bool, Error> {
        self.custody.acquire(|s| match s {
            Custody::Resident(key, _) if *key == origin => Ok(false),
            Custody::Returned(key, _) if *key == origin => Ok(true),
            _ => Err(Error::Gone),
        })?
    }
}

impl Published<CageOwner> {
    pub fn reference(&self) -> Result<CageLocator, Error> {
        self.slot.custody.acquire(|s| match s {
            Custody::Resident(key, owner) if *key == self.origin => Ok(owner.reference()),
            _ => Err(Error::Gone),
        })?
    }
}

impl<T> ObjectSlot<T> {
    pub(super) fn origin(&self) -> &Root {
        &self.origin
    }

    pub(super) fn custody_vacant(&self, held: &mut TurnAccess<'_>) -> bool {
        matches!(held.access(&self.custody), Some(Custody::Vacant))
    }

    pub(super) fn reside(&self, held: &mut TurnAccess<'_>, origin: RootRef, object: T) {
        *held.access(&self.custody).expect("protected custody") = Custody::Resident(origin, object);
    }

    pub(super) fn finish_return(
        &self,
        held: &mut TurnAccess<'_>,
        origin: RootRef,
    ) -> Result<(), Error> {
        let custody = held.access(&self.custody).ok_or(Error::Protection)?;
        if !matches!(custody, Custody::Returned(key, None) if *key == origin) {
            return Err(Error::Gone);
        }
        origin.retire(held)?;
        let custody = held
            .access(&self.custody)
            .expect("protected return position");
        *custody = Custody::Vacant;
        Ok(())
    }
}
