//! Transfer of the unique Cell disposition, independent of ordinary grants.

use crate::basis::cell::{Cell, CellTurn, Error, GeneralMaterial, GeneralRecord};
use crate::metal::memory::allocator::treaty::Retired;

impl Cell {
    /// End the original ordinary physical use only after every registered
    /// access has settled. The caller owns this exact disposition and
    /// retains the original Cell Turn until it publishes the return.
    pub(in crate::basis::cell) unsafe fn retire_ordinary(
        &self,
        held: &mut CellTurn<'_>,
    ) -> Result<Retired, Error> {
        let slot = self
            .state(held)?
            .ordinary_mut()
            .map_err(|_| Error::Access)?;
        let record = slot.record()?;
        if !slot.accesses.is_empty() || !matches!(record.storage, GeneralMaterial::Retained(_)) {
            return Err(Error::Access);
        }
        let GeneralRecord {
            allocation,
            storage,
            ..
        } = slot.record.take().expect("validated Cell");
        let _ended = match storage {
            GeneralMaterial::Retained(mapping) => mapping,
            GeneralMaterial::WithCareReceiver => unreachable!("validated retained storage"),
        };
        Ok(unsafe { allocation.retire() })
    }
}

mod ordinary {
    use super::Retired;
    use crate::basis::cell::{
        Admission, Cell, CellId, CellLocator, CellStorage, Error, TurnAccess, TurnLock, TurnMode,
        TurnPlan, TurnWorkspace, UseCursor,
    };

    impl CellLocator {
        pub(in crate::basis) fn check_open(self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
            let state = held.access(&self.slot.0).expect("original Cell");
            if state.generation != Some(self.id.generation) {
                return Err(Error::Scope);
            }
            let record = state.ordinary()?.record()?;
            if record.admission != Admission::Open {
                return Err(Error::Shut);
            }
            Ok(())
        }

        /// Confirm that the original generation no longer owns physical
        /// material. A later instance in the same slot is not this Cell.
        pub(in crate::basis) fn check_retired(
            self,
            held: &mut TurnAccess<'_>,
        ) -> Result<(), Error> {
            let state = held.access(&self.slot.0).ok_or(Error::Scope)?;
            if state.generation == Some(self.id.generation) && state.is_live() {
                return Err(Error::Access);
            }
            Ok(())
        }
    }

    impl Cell {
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
        pub(in crate::basis::cell) fn prepay_return(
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
        pub(in crate::basis::cell) fn cancel_return(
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
            state.ordinary_mut()?.record_mut()?.admission = Admission::Shut;
            Ok(())
        }
    }

    /// Prepaid stable receiving position for a released ordinary Holding.
    /// Its Cell remains here while the real native/ordinary accesses drain.
    /// It owns the disposition, not the source grant or an allocator policy.
    pub struct CellReturn(TurnLock<ReturnState>);

    enum ReturnState {
        Vacant,
        Reserved(CellId),
        Received(Cell),
    }

    impl ReturnState {
        fn received(&self) -> Option<&Cell> {
            match self {
                Self::Received(cell) => Some(cell),
                _ => None,
            }
        }
    }

    impl CellReturn {
        pub const fn new() -> Self {
            Self(TurnLock::new(ReturnState::Vacant))
        }

        pub fn observe(&self) -> Result<Option<CellId>, Error> {
            Ok(self.0.acquire(|state| state.received().map(Cell::id))?)
        }

        pub(in crate::basis) fn observe_locked(&self, held: &mut TurnAccess<'_>) -> Option<CellId> {
            held.access(&self.0)
                .expect("original Cell return receiver")
                .received()
                .map(Cell::id)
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
        /// relation. An ordinary receiver cannot substitute for a prepaid one.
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
        pub(in crate::basis) fn receive_disposition(&self, held: &mut TurnAccess<'_>, cell: Cell) {
            if cell.returning.is_some() {
                self.receive_reserved(held, cell);
            } else {
                self.receive(held, cell);
            }
        }

        /// Observe prepaid capacity, not a received disposition or authority.
        pub fn reservation(&self) -> Result<Option<CellId>, Error> {
            Ok(self.0.acquire(|state| match state {
                ReturnState::Reserved(cell) => Some(*cell),
                _ => None,
            })?)
        }

        /// Fund the exact original Cell's return position during publication.
        pub(in crate::basis::cell) fn reserve(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            self.check_empty(held)?;
            *held.access(&self.0).expect("preflighted return receiver") = ReturnState::Reserved(id);
            Ok(())
        }

        pub(in crate::basis::cell) fn check_reserved(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            match held.access(&self.0).expect("original Cell return receiver") {
                ReturnState::Reserved(original) if *original == id => Ok(()),
                _ => Err(Error::Scope),
            }
        }

        /// End a reservation only while the original object retains the Cell.
        pub(in crate::basis::cell) fn cancel_reserved(
            &self,
            held: &mut TurnAccess<'_>,
            id: CellId,
        ) -> Result<(), Error> {
            self.check_reserved(held, id)?;
            *held.access(&self.0).expect("original return receiver") = ReturnState::Vacant;
            Ok(())
        }

        pub(in crate::basis::cell) fn receive_reserved(
            &self,
            held: &mut TurnAccess<'_>,
            mut cell: Cell,
        ) {
            assert!(
                cell.returning
                    .is_some_and(|receiver| core::ptr::eq(receiver, self))
            );
            self.check_reserved(held, cell.id())
                .expect("preflighted original return reservation");
            cell.returning = None;
            *held.access(&self.0).expect("original return receiver") = ReturnState::Received(cell);
        }

        pub(in crate::basis) fn receive(&self, held: &mut TurnAccess<'_>, cell: Cell) {
            assert!(
                cell.returning.is_none(),
                "ordinary return cannot consume a prepaid Cell"
            );
            let receiver = held.access(&self.0).expect("original Cell return receiver");
            assert!(matches!(receiver, ReturnState::Vacant));
            *receiver = ReturnState::Received(cell);
        }

        pub(in crate::basis) fn slot(&self, id: CellId) -> Result<&'static CellStorage, Error> {
            self.0.acquire(|state| {
                state
                    .received()
                    .filter(|cell| cell.id() == id)
                    .map(Cell::slot)
                    .ok_or(Error::Scope)
            })?
        }

        pub fn closed_accesses(&self, id: CellId) -> Result<UseCursor, Error> {
            UseCursor::new(id, self.slot(id)?)
        }

        /// Transfer the actual retired allocation to the original durable
        /// return owner. On failure retain the entire Cell disposition.
        ///
        /// # Safety
        /// Preserve the original qualified working mapping through this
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
        /// The original working mapping remains valid through this transfer.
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
                .received()
                .filter(|cell| cell.id() == id)
                .ok_or(Error::Scope)?;
            let retired = unsafe { cell.retire_ordinary(&mut locked) }?;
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

pub use ordinary::CellReturn;
