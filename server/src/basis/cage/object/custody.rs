//! Original object material and its prepaid return position.
use super::{CageLocator, CageOwner, Error, Published, ReturnedObject};
use crate::{
    basis::pend::{PendPool, RecordCursor, RecordDiscovery, Root, RootRef},
    utils::identity::treaty::{Generation, Location, Outcome},
    utils::sync::treaty::{TurnAccess, TurnLock, TurnPlan},
};

// Custody must reject stale receipts under its own Turn, even when the
// caller holds no Root protection. Detachment keeps the value until taken
// and the original generation until the last retained root is returned.
type Custody<T> = Outcome<core::convert::Infallible, (Generation, T), (Generation, Option<T>)>;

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
            custody: TurnLock::new(Outcome::Vacant),
        }
    }

    pub const fn new() -> Self {
        Self {
            origin: Root::new(),
            custody: TurnLock::new(Outcome::Vacant),
        }
    }
}
impl<T> Default for ObjectSlot<T> {
    fn default() -> Self {
        Self::new()
    }
}

pub(super) trait ReturnCustody {
    fn origin(&self) -> &Root;
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>);
    fn detach(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<(), Error>;
}

impl<T> ReturnCustody for ObjectSlot<T> {
    fn origin(&self) -> &Root {
        &self.origin
    }
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.custody);
    }
    fn detach(
        &'static self,
        held: &mut TurnAccess<'_>,
        generation: Generation,
    ) -> Result<(), Error> {
        let s = held.access(&self.custody).ok_or(Error::Protection)?;
        if !matches!(s, Outcome::Ready((key, _)) if *key == generation) {
            return Err(Error::Gone);
        }
        assert!(s.forget(|(key, value)| Some((key, Some(value)))));
        Ok(())
    }
}

impl<T: Send + 'static> ObjectSlot<T> {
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
    pub(in crate::basis) fn retained_mut_at<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
        key: RootRef,
    ) -> Result<&'a mut T, Error> {
        match held.access(&self.custody).ok_or(Error::Protection)? {
            Outcome::Ready((generation, value)) | Outcome::Closing((generation, Some(value)))
                if self.origin.local(key) == Some(*generation) =>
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
            Outcome::Ready((generation, value)) if self.origin.local(key) == Some(*generation) => {
                Ok(value)
            }
            _ => Err(Error::Gone),
        }
    }
}

impl<T: Send + 'static> Published<T> {
    pub(in crate::basis) fn plan_custody(&self, plan: &mut TurnPlan<'_, '_>) {
        self.position.storage.plan(plan);
    }

    pub(in crate::basis) fn resident<'a>(
        &self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a T, Error> {
        self.position.storage.resident_at(held, self.origin())
    }

    /// Edit only the domain object in the exact protected resident custody.
    /// The directory and Root remain owned by Cage and Pend.
    pub(in crate::basis) fn update_resident<R>(
        &self,
        held: &mut TurnAccess<'_>,
        update: impl FnOnce(&mut T) -> R,
    ) -> Result<R, Error> {
        self.position
            .storage
            .resident_mut_at(held, self.origin())
            .map(update)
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
        Ok(supply.discover_root(self.position.origin(), cursor, budget)?)
    }

    pub fn take(&self) -> Result<T, Error> {
        self.position.storage.custody.acquire(|s| match s {
            Outcome::Closing((key, value)) if *key == self.position.generation => {
                value.take().ok_or(Error::Gone)
            }
            _ => Err(Error::Gone),
        })?
    }
}

impl<T> ObjectSlot<T> {
    pub fn returned(&'static self) -> Result<Option<ReturnedObject<T>>, Error> {
        Ok(self.custody.acquire(|state| match state {
            Outcome::Closing((generation, _)) => Some(ReturnedObject {
                position: Location {
                    storage: self,
                    generation: *generation,
                },
            }),
            _ => None,
        })?)
    }

    pub(in crate::basis) fn take_returned_if(
        &'static self,
        original: RootRef,
        ready: impl FnOnce(&T) -> bool,
    ) -> Result<(ReturnedObject<T>, Option<T>), Error> {
        self.custody.acquire(|state| {
            let Outcome::Closing((generation, value)) = state else {
                return Err(Error::Pending);
            };
            if self.origin.local(original) != Some(*generation) {
                return Err(Error::Gone);
            }
            if value.as_ref().is_some_and(|value| !ready(value)) {
                return Err(Error::Pending);
            }
            Ok((
                ReturnedObject {
                    position: Location {
                        storage: self,
                        generation: *generation,
                    },
                },
                value.take(),
            ))
        })?
    }

    pub(super) fn is_returned(&self, generation: Generation) -> Result<bool, Error> {
        self.custody.acquire(|s| match s {
            Outcome::Ready((key, _)) if *key == generation => Ok(false),
            Outcome::Closing((key, _)) if *key == generation => Ok(true),
            _ => Err(Error::Gone),
        })?
    }
}

impl Published<CageOwner> {
    pub fn reference(&self) -> Result<CageLocator, Error> {
        self.position.storage.custody.acquire(|s| match s {
            Outcome::Ready((key, owner)) if *key == self.position.generation => {
                Ok(owner.reference())
            }
            _ => Err(Error::Gone),
        })?
    }
}

impl<T> ObjectSlot<T> {
    pub(super) fn custody_vacant(&self, held: &mut TurnAccess<'_>) -> bool {
        matches!(held.access(&self.custody), Some(Outcome::Vacant))
    }

    pub(super) fn reside(&self, held: &mut TurnAccess<'_>, generation: Generation, object: T) {
        *held.access(&self.custody).expect("protected custody") =
            Outcome::Ready((generation, object));
    }

    pub(super) fn finish_return(
        &self,
        held: &mut TurnAccess<'_>,
        origin: RootRef,
    ) -> Result<(), Error> {
        let custody = held.access(&self.custody).ok_or(Error::Protection)?;
        if !matches!(custody, Outcome::Closing((generation, None)) if self.origin.local(origin) == Some(*generation))
        {
            return Err(Error::Gone);
        }
        origin.retire(held)?;
        let custody = held
            .access(&self.custody)
            .expect("protected return position");
        custody.finish_closing();
        Ok(())
    }
}
