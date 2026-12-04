//! The independently retained DELETE admission and terminal result.

use super::super::{
    DirectSlot, Error, Flat, FlatId, FlatPermit, FlatRight, FlatSlot, HoldingAccess,
    RecoveryConsent, RecoveryHolding, RecoveryOffer, RecoveryPermit, RecoveryReceiver,
    RecoveryRole, TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace,
    content::DELETE_POSITION,
};
use super::FlatReturn;
use crate::basis::{cell::CellReturn, pend::first_issue};
use limen_treaty::model::{PageCount, PageRange, PageSize};

#[derive(Clone, Copy)]
pub(super) struct Binding {
    pub(super) id: FlatId,
    pages: PageCount,
    granule: PageSize,
    slot: &'static FlatSlot,
}

impl Binding {
    fn new(flat: &Flat) -> Self {
        Self {
            id: flat.id,
            pages: flat.pages,
            granule: flat.granule,
            slot: flat.slot,
        }
    }

    fn flat(self) -> Flat {
        Flat {
            id: self.id,
            pages: self.pages,
            granule: self.granule,
            slot: self.slot,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Record {
    Vacant,
    Held {
        binding: Binding,
        holding: DeleteHolding,
    },
    Shutting(Binding),
    Retired(DeleteReceipt),
}

#[derive(Clone, Copy)]
pub(super) enum DeleteHolding {
    Ordinary(HoldingAccess<FlatPermit>),
    Recoverable(RecoveryHolding),
}

impl Record {
    pub(super) fn belongs_to(self, flat: FlatId) -> bool {
        match self {
            Self::Vacant => false,
            Self::Held { binding, .. } | Self::Shutting(binding) => binding.id == flat,
            Self::Retired(receipt) => receipt.flat == flat,
        }
    }
}

/// A prepaid independent DELETE position for a trusted Flat constructor.
/// Its dedicated Cell receiver supplies one outstanding handoff at a time.
pub struct FlatRetirement {
    root: DirectSlot<FlatPermit>,
    recoverable: RecoveryReceiver,
    pub(super) record: TurnLock<Record>,
    pub(super) returning: CellReturn,
}

impl FlatRetirement {
    pub const fn new() -> Self {
        Self {
            root: DirectSlot::new(),
            recoverable: RecoveryReceiver::new(),
            record: TurnLock::new(Record::Vacant),
            returning: CellReturn::new(),
        }
    }

    pub(in crate::basis::flat) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
        self.root.plan(plan);
        plan.insert(&self.record)
            .expect("original Flat retirement position");
    }

    pub(in crate::basis::flat) fn preflight_publication(
        &'static self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        if !matches!(
            held.access(&self.record)
                .expect("original Flat retirement position"),
            Record::Vacant
        ) {
            return Err(Error::Conflict);
        }
        self.root.check_publication(held)?;
        Ok(())
    }

    pub(in crate::basis::flat) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        range: PageRange,
    ) -> FlatDelete {
        let permit = FlatPermit {
            flat: flat.id,
            range,
            right: FlatRight::Delete,
        };
        let (holding, _) = self
            .root
            .publish(held, permit)
            .expect("preflighted Flat DELETE root");
        *held
            .access(&self.record)
            .expect("original Flat retirement position") = Record::Held {
            binding: Binding::new(flat),
            holding: DeleteHolding::Ordinary(holding),
        };
        FlatDelete {
            owner: self,
            flat: flat.id,
        }
    }

    /// Claim the resident original DELETE receiver through its real owner.
    /// The role cannot be released by a caller before DELETE acceptance.
    pub fn claim_recoverable(&'static self) -> Result<RecoveryDeleteReceiver, Error> {
        Ok(RecoveryDeleteReceiver(self.recoverable.claim()?))
    }

    pub(in crate::basis::flat) fn plan_recovery(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.record)
            .expect("original Flat retirement position");
    }

    pub(in crate::basis::flat) fn receives_delete(&self, delete: &RecoveryConsent) -> bool {
        self.recoverable.matches_consent(delete)
    }

    pub(in crate::basis::flat) fn preflight_recovery(
        &'static self,
        held: &mut TurnAccess<'_>,
        delete: &RecoveryConsent,
    ) -> Result<(), Error> {
        if !self.receives_delete(delete) {
            return Err(Error::Scope);
        }
        if !matches!(
            held.access(&self.record)
                .expect("original Flat retirement position"),
            Record::Vacant
        ) {
            return Err(Error::Conflict);
        }
        Ok(())
    }

    pub(in crate::basis::flat) fn publish_recovery(
        &'static self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        delete: RecoveryConsent,
    ) {
        let holding = self
            .recoverable
            .installed(held, delete)
            .expect("jointly published DELETE");
        *held
            .access(&self.record)
            .expect("original Flat retirement position") = Record::Held {
            binding: Binding::new(flat),
            holding: DeleteHolding::Recoverable(holding),
        };
    }

    pub(in crate::basis::flat) fn recovery_returns(&self) -> &CellReturn {
        &self.returning
    }

    /// Reacquire the exact original closure work without the initiating
    /// binding. This position is held by the trusted, independent owner.
    pub fn resume(&'static self) -> Result<Option<(Flat, FlatDelete)>, Error> {
        let binding = self.record.acquire(|record| match *record {
            Record::Held { binding, .. } | Record::Shutting(binding) => Some(binding),
            _ => None,
        })?;
        Ok(binding.map(|binding| {
            (
                binding.flat(),
                FlatDelete {
                    owner: self,
                    flat: binding.id,
                },
            )
        }))
    }
}

/// The real resident DELETE recipient's consent-only side. The publication
/// installs its operative holding into the retirement owner itself.
pub struct RecoveryDeleteReceiver(first_issue::Receiver<FlatId, RecoveryPermit>);

impl RecoveryDeleteReceiver {
    pub fn consent(
        &self,
        offer: RecoveryOffer,
        flat: FlatId,
        permit: RecoveryPermit,
        mode: TurnMode,
    ) -> Result<RecoveryConsent, Error> {
        if permit.role() != RecoveryRole::Delete {
            return Err(Error::Scope);
        }
        Ok(self.0.consent(offer, DELETE_POSITION, flat, permit, mode)?)
    }

    pub fn withdraw(&self, consent: RecoveryConsent) -> Result<(), Error> {
        Ok(self.0.withdraw(consent)?)
    }
}

impl Default for FlatRetirement {
    fn default() -> Self {
        Self::new()
    }
}

/// The exact original independent DELETE holding. Acceptance consumes its
/// live root once and leaves the original resident advancement record.
#[derive(Clone, Copy)]
pub struct FlatDelete {
    pub(super) owner: &'static FlatRetirement,
    pub(super) flat: FlatId,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DeleteReceipt {
    pub(super) flat: FlatId,
}

impl DeleteReceipt {
    pub fn flat(self) -> FlatId {
        self.flat
    }
}

impl FlatDelete {
    pub(in crate::basis::flat) fn plan(self, plan: &mut TurnPlan<'_, '_>) {
        plan.insert(&self.owner.record)
            .expect("original Flat retirement record");
    }

    pub(super) fn record<'a>(self, held: &'a mut TurnAccess<'_>) -> Result<&'a mut Record, Error> {
        let record = held
            .access(&self.owner.record)
            .expect("original Flat retirement record");
        if !record.belongs_to(self.flat) {
            return Err(Error::Gone);
        }
        Ok(record)
    }

    pub(in crate::basis::flat) fn check_accepted(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
    ) -> Result<(), Error> {
        if self.flat != flat || !matches!(*self.record(held)?, Record::Shutting(_)) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    pub(in crate::basis::flat) fn check_recovery_withdrawal(
        self,
        held: &mut TurnAccess<'_>,
        flat: FlatId,
        owner: &FlatRetirement,
    ) -> Result<(), Error> {
        if self.flat != flat || !core::ptr::eq(self.owner, owner) {
            return Err(Error::Scope);
        }
        match *self.record(held)? {
            Record::Held {
                holding: DeleteHolding::Recoverable(_),
                ..
            }
            | Record::Shutting(_) => Ok(()),
            _ => Err(Error::Scope),
        }
    }

    /// A bound view of the dedicated return position. It exposes no ability
    /// to insert a disposition or to operate on a later Flat generation.
    pub fn receiver(self) -> FlatReturn {
        FlatReturn(self)
    }

    /// Read the original terminal decision even after a different
    /// retirement owner receives a new Flat in the same instance slot.
    pub fn receipt(self) -> Result<Option<DeleteReceipt>, Error> {
        self.owner.record.acquire(|record| {
            if !record.belongs_to(self.flat) {
                return Err(Error::Gone);
            }
            Ok(match *record {
                Record::Retired(receipt) => Some(receipt),
                _ => None,
            })
        })?
    }

    /// End retention of the original terminal record after the return
    /// owner has handed off its last Cell to original source retirement.
    pub fn acknowledge(self, receipt: DeleteReceipt, mode: TurnMode) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        self.plan_acknowledgement(&mut plan);
        plan.acquire(mode, |held| {
            self.check_acknowledgement(held, receipt)?;
            self.finish_acknowledgement(held);
            Ok(())
        })?
    }

    pub(in crate::basis) fn plan_acknowledgement(self, plan: &mut TurnPlan<'_, '_>) {
        self.plan(plan);
        self.owner.returning.plan(plan);
    }

    pub(in crate::basis) fn check_acknowledgement(
        self,
        held: &mut TurnAccess<'_>,
        receipt: DeleteReceipt,
    ) -> Result<(), Error> {
        if !matches!(*self.record(held)?, Record::Retired(original) if original == receipt) {
            return Err(Error::Scope);
        }
        Ok(self.owner.returning.check_empty(held)?)
    }

    pub(in crate::basis) fn finish_acknowledgement(self, held: &mut TurnAccess<'_>) {
        *self
            .record(held)
            .expect("preflighted original delete receipt") = Record::Vacant;
    }
}
