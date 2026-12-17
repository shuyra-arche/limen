//! The independently retained DELETE admission and terminal result.

use super::super::{
    Error, Flat, FlatId, HeldAt, Phase, RecoveryConsent, RecoveryHolding, RecoveryOffer,
    RecoveryPermit, RecoveryReceiver, RecoveryRole, SlotRecord, State, TurnAccess, TurnLock,
    TurnMode, TurnPlan, TurnWorkspace, data::DELETE_POSITION,
};
use super::FlatReturn;
use crate::{
    basis::{cage::consent, cell::CellReturn},
    utils::identity::treaty::Outcome,
};

// A pending binding survives loss of every caller. The original Flat alone
// decides whether DELETE has been accepted. Only the receipt can outlive it.
pub(super) type Record = Outcome<(Flat, Option<RecoveryHolding>), DeleteReceipt>;

impl Record {
    pub(super) fn belongs_to(&self, flat: FlatId) -> bool {
        match self {
            Self::Pending((binding, _)) => binding.id == flat,
            Self::Ready(receipt) => receipt.flat == flat,
            _ => false,
        }
    }
}

/// A prepaid independent DELETE position for a trusted Flat constructor.
/// Its dedicated Cell receiver supplies one outstanding handoff at a time.
pub struct FlatRetirement {
    recoverable: Option<&'static RecoveryReceiver>,
    pub(super) record: TurnLock<Record>,
    pub(super) returning: CellReturn,
}

impl FlatRetirement {
    pub const fn new() -> Self {
        Self {
            recoverable: None,
            record: TurnLock::new(Record::Vacant),
            returning: CellReturn::new(),
        }
    }

    pub(in crate::basis::flat) fn plan_publication(&'static self, plan: &mut TurnPlan<'_, '_>) {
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
        Ok(())
    }

    pub(in crate::basis::flat) fn publish(
        &'static self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        delete: Option<RecoveryConsent>,
    ) -> FlatDelete {
        let grant = delete.map(|consent| {
            self.recoverable
                .expect("preflighted DELETE recipient")
                .installed(held, consent)
                .expect("jointly published DELETE")
        });
        *held
            .access(&self.record)
            .expect("original Flat retirement position") = Record::Pending((flat.rebind(), grant));
        FlatDelete {
            owner: self,
            flat: flat.id,
        }
    }

    /// Only a Recoverable publication needs a separate consent position.
    /// Claim it here so the caller receives only the consent side and cannot
    /// release an installed role before the independent owner accepts DELETE.
    pub fn with_recovery(
        target: &'static RecoveryReceiver,
    ) -> Result<(Self, RecoveryDeleteReceiver), Error> {
        let receiver = RecoveryDeleteReceiver(target.claim()?);
        Ok((
            Self {
                recoverable: Some(target),
                ..Self::new()
            },
            receiver,
        ))
    }

    pub(in crate::basis::flat) fn receives_delete(&self, delete: &RecoveryConsent) -> bool {
        self.recoverable
            .is_some_and(|target| target.matches_consent(delete))
    }

    pub(in crate::basis::flat) fn preflight_recovery(
        &'static self,
        held: &mut TurnAccess<'_>,
        delete: &RecoveryConsent,
    ) -> Result<(), Error> {
        if !self.receives_delete(delete) {
            return Err(Error::Scope);
        }
        self.preflight_publication(held)
    }

    pub(in crate::basis::flat) fn recovery_returns(&self) -> &CellReturn {
        &self.returning
    }

    /// Reacquire the exact original closure work without the initiating
    /// binding. This position is held by the trusted, independent owner.
    pub fn resume(&'static self) -> Result<Option<(Flat, FlatDelete)>, Error> {
        self.record
            .acquire(|record| {
                let (binding, _) = record.pending()?;
                Some((
                    binding.rebind(),
                    FlatDelete {
                        owner: self,
                        flat: binding.id,
                    },
                ))
            })
            .map_err(Error::from)
    }
}

/// The resident DELETE recipient's consent-only side. The publication
/// installs its operative holding into the retirement owner itself.
pub struct RecoveryDeleteReceiver(consent::Receiver<FlatId, RecoveryPermit>);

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

    fn pending<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        flat: &Flat,
    ) -> Result<(&'a State, bool), Error> {
        if self.flat != flat.id {
            return Err(Error::Scope);
        }
        let (_, grant) = self.record(held)?.pending().ok_or(Error::Scope)?;
        let appointed = grant.is_some();
        let state = flat.locked(held)?;
        if !core::ptr::eq(state.instance()?.retirement, self.owner) {
            return Err(Error::Scope);
        }
        Ok((state, appointed))
    }

    pub(in crate::basis::flat) fn head<'a>(
        self,
        held: &'a mut TurnAccess<'_>,
        flat: &Flat,
        expected: HeldAt,
    ) -> Result<&'a SlotRecord, Error> {
        self.pending(held, flat)?.0.check_retirement_head(expected)
    }

    /// A Candidate can also be withdrawn before DELETE by the appointed
    /// recipient. A Resident or an ordinary Slot needs the accepted head.
    pub(in crate::basis::flat) fn check_withdrawal(
        self,
        held: &mut TurnAccess<'_>,
        flat: &Flat,
        at: HeldAt,
    ) -> Result<(), Error> {
        let (state, appointed) = self.pending(held, flat)?;
        if matches!(
            state.original(at)?.residence(),
            Some(super::Residence::Candidate)
        ) {
            state.source()?;
            if !appointed && state.phase() != Phase::Retiring {
                return Err(Error::Scope);
            }
        } else {
            state.check_retirement_head(at)?;
        }
        Ok(())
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
                Record::Ready(receipt) => Some(receipt),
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
        if !matches!(*self.record(held)?, Record::Ready(original) if original == receipt) {
            return Err(Error::Scope);
        }
        Ok(self.owner.returning.check_empty(held)?)
    }

    pub(in crate::basis) fn finish_acknowledgement(self, held: &mut TurnAccess<'_>) {
        assert!(
            self.record(held)
                .expect("preflighted original delete receipt")
                .forget(|_| None)
        );
    }
}
