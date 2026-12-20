//! Transfer of the unique Cell disposition, independent of general grants.

use crate::basis::material::{CellTurn, Disposition, Error, GeneralMaterial, GeneralRecord};
use crate::utils::allocator::treaty::Retired;

impl Disposition {
    /// End the original general physical use only after every registered
    /// access has settled. The caller owns this exact disposition and
    /// retains the original Cell Turn until it publishes the return.
    pub(in crate::basis::material) unsafe fn retire_general(
        &self,
        held: &mut CellTurn<'_>,
    ) -> Result<Retired, Error> {
        let slot = self.state(held)?.general_mut().map_err(|_| Error::Access)?;
        let record = slot.record()?;
        if !slot.drained() || matches!(record.storage, GeneralMaterial::WithCareReceiver) {
            return Err(Error::Access);
        }
        let GeneralRecord {
            plot: allocation, ..
        } = slot.record.take().expect("validated Cell");
        Ok(unsafe { allocation.retire() })
    }
}

mod general {
    use super::Retired;
    use crate::basis::{
        cell::CellId,
        material::{
            CellLocator, CellStorage, Disposition, Error, TurnAccess, TurnLock, TurnMode, TurnPlan,
            TurnWorkspace, grip,
        },
    };
    use crate::utils::identity::treaty::Outcome;

    impl CellLocator {
        pub(in crate::basis) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
            let state = held.access(&self.slot().0).expect("original Cell");
            if state.generation != Some(self.id().generation) {
                return Err(Error::Scope);
            }
            let record = state.general()?.record()?;
            if !record.admission.is_open() {
                return Err(Error::Shut);
            }
            Ok(())
        }
    }

    impl CellStorage {
        /// Confirm that the original generation no longer owns physical
        /// material. A later instance in the same slot is not this Cell.
        pub(in crate::basis) fn check_retired(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            if !id.names_storage(self) {
                return Err(Error::Scope);
            }
            let state = held.access(&self.0).ok_or(Error::Scope)?;
            if state.generation == Some(id.generation) && state.is_live() {
                return Err(Error::Access);
            }
            Ok(())
        }
    }

    impl Disposition {
        pub(in crate::basis) fn reference(&self) -> CellLocator {
            self.reference
        }

        /// Discover the return relation carried by this exact disposition.
        /// The pointer is not permission to receive or retire another Cell.
        pub(in crate::basis) fn prepaid_return(&self) -> Option<&'static CellReturn> {
            self.returning
        }

        pub(in crate::basis) fn check_convertible(&self) -> Result<(), Error> {
            if self.returning.is_some() {
                return Err(Error::Access);
            }
            Ok(())
        }

        /// Bind a prepaid exit to the unique physical disposition.
        pub(in crate::basis::material) fn prepay_return(
            &mut self,
            held: &mut TurnAccess<'_>,
            receiver: &'static CellReturn,
        ) -> Result<(), Error> {
            if self.returning.is_some() {
                return Err(Error::Occupied);
            }
            receiver.reserve(held, self.id())?;
            self.returning = Some(receiver);
            Ok(())
        }

        /// Cancel only while this exact disposition is in hand.
        pub(in crate::basis::material) fn cancel_return(
            &mut self,
            held: &mut TurnAccess<'_>,
        ) -> Result<(), Error> {
            let receiver = self.returning.ok_or(Error::Scope)?;
            receiver.cancel_reserved(held, self.id())?;
            self.returning = None;
            Ok(())
        }

        pub(in crate::basis) fn shut_disposition(
            &self,
            held: &mut TurnAccess<'_>,
        ) -> Result<(), Error> {
            self.reference.check_open(held)?;
            let state = held.access(&self.slot().0).expect("original Cell");
            state.general_mut()?.record_mut()?.admission.shut()
        }
    }

    /// Prepaid stable receiving position for a released general Cell.
    /// Its Cell remains here while the real native/general uses drain.
    /// It owns the disposition, not the source grant or an allocator policy.
    pub struct CellReturn(TurnLock<ReturnState>);

    type ReturnState = Outcome<CellId, Disposition>;

    impl CellReturn {
        pub const fn new() -> Self {
            Self(TurnLock::new(ReturnState::Vacant))
        }

        pub fn observe(&self) -> Result<Option<CellId>, Error> {
            Ok(self.0.acquire(|state| state.ready().map(Disposition::id))?)
        }

        pub(in crate::basis) fn observe_locked(&self, held: &mut TurnAccess<'_>) -> Option<CellId> {
            held.access(&self.0)
                .expect("original Cell return receiver")
                .ready()
                .map(Disposition::id)
        }

        pub(in crate::basis) fn plan<'a>(&'a self, plan: &mut TurnPlan<'a, '_>) {
            plan.insert(&self.0).expect("original Cell return receiver");
        }

        pub(in crate::basis) fn check_empty(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
            match held.access(&self.0).expect("original Cell return receiver") {
                ReturnState::Vacant => Ok(()),
                _ => Err(Error::Occupied),
            }
        }

        /// Check the receiver against the actual linear disposition's return
        /// relation. A general receiver cannot substitute for a prepaid one.
        pub(in crate::basis) fn check_disposition(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
            prepaid: Option<&'static CellReturn>,
        ) -> Result<(), Error> {
            match prepaid {
                Some(original) if core::ptr::eq(original, self) => self.check_reserved(held, id),
                Some(_) => Err(Error::Scope),
                None => self.check_empty(held),
            }
        }

        /// Commit the disposition to the receiver checked in this same Turn.
        pub(in crate::basis) fn receive_disposition(
            &self,
            held: &mut TurnAccess<'_>,
            cell: Disposition,
        ) {
            if cell.returning.is_some() {
                self.receive_reserved(held, cell);
            } else {
                self.receive(held, cell);
            }
        }

        /// Observe prepaid capacity, not a received disposition or authority.
        pub fn reservation(&self) -> Result<Option<CellId>, Error> {
            Ok(self.0.acquire(|state| state.pending().copied())?)
        }

        /// Fund the exact original Cell's return position during publication.
        pub(in crate::basis::material) fn reserve(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            self.check_empty(held)?;
            *held.access(&self.0).expect("preflighted return receiver") = ReturnState::Pending(id);
            Ok(())
        }

        pub(in crate::basis::material) fn check_reserved(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            match held.access(&self.0).expect("original Cell return receiver") {
                ReturnState::Pending(original) if *original == id => Ok(()),
                _ => Err(Error::Scope),
            }
        }

        /// End a reservation only while the original object retains the Cell.
        pub(in crate::basis::material) fn cancel_reserved(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            self.check_reserved(held, id)?;
            *held.access(&self.0).expect("original return receiver") = ReturnState::Vacant;
            Ok(())
        }

        pub(in crate::basis::material) fn receive_reserved(
            &self,
            held: &mut TurnAccess<'_>,
            mut cell: Disposition,
        ) {
            assert!(
                cell.returning
                    .is_some_and(|receiver| core::ptr::eq(receiver, self))
            );
            self.check_reserved(held, cell.id())
                .expect("preflighted original return reservation");
            cell.returning = None;
            held.access(&self.0)
                .expect("original return receiver")
                .resolve(cell);
        }

        pub(in crate::basis) fn receive(&self, held: &mut TurnAccess<'_>, cell: Disposition) {
            assert!(
                cell.returning.is_none(),
                "general return cannot consume a prepaid Cell"
            );
            let receiver = held.access(&self.0).expect("original Cell return receiver");
            assert!(matches!(receiver, ReturnState::Vacant));
            *receiver = ReturnState::Ready(cell);
        }

        pub(in crate::basis) fn slot(&self, id: CellId) -> Result<&'static CellStorage, Error> {
            self.0.acquire(|state| {
                state
                    .ready()
                    .filter(|cell| cell.id() == id)
                    .map(Disposition::slot)
                    .ok_or(Error::Scope)
            })?
        }

        pub fn closed_accesses(&self, id: CellId) -> Result<grip::Scan, Error> {
            grip::Scan::new(id, self.slot(id)?)
        }

        /// Transfer the actual retired allocation to the original durable
        /// return owner. On failure retain the entire Cell disposition.
        ///
        /// # Safety
        /// Preserve any retained working mapping through this
        /// transfer; the receiver must remain live until source settlement.
        pub unsafe fn retire(
            &self,
            id: CellId,
            receiver: &mut Option<Retired>,
            mode: TurnMode,
        ) -> Result<(), Error> {
            if receiver.is_some() {
                return Err(Error::Occupied);
            }
            let slot = self.slot(id)?;
            let mut workspace = TurnWorkspace::<2>::new();
            let mut plan = workspace.plan();
            self.plan(&mut plan);
            slot.plan(&mut plan);
            plan.acquire(mode, |held| unsafe {
                self.retire_locked(held, slot, id, receiver)
            })?
        }

        /// Check and transfer the original disposition under a caller's
        /// additional owner protection, with the same exact Cell check.
        ///
        /// # Safety
        /// Any retained working mapping remains valid through this transfer.
        pub(in crate::basis) unsafe fn retire_locked(
            &self,
            held: &mut TurnAccess<'_>,
            slot: &'static CellStorage,
            id: CellId,
            receiver: &mut Option<Retired>,
        ) -> Result<(), Error> {
            if receiver.is_some() {
                return Err(Error::Occupied);
            }
            let (state, mut locked) = slot.together(held, &self.0);
            let cell = state
                .ready()
                .filter(|cell| cell.id() == id)
                .ok_or(Error::Scope)?;
            let retired = unsafe { cell.retire_general(&mut locked) }?;
            *receiver = Some(retired);
            *state = ReturnState::Vacant;
            Ok(())
        }
    }

    impl Default for CellReturn {
        fn default() -> Self {
            Self::new()
        }
    }
}

pub use general::CellReturn;
