//! Content decisions from a real Recoverable Flat's source authority.

use core::num::NonZeroUsize;

pub(in crate::basis) struct IssueSeal(());

use crate::basis::cage::consent::{self, IssueId, RECEIPT_PINS, RECEIPT_TURNS, ReceiveId};

use super::super::{Error, Flat, State, TurnMode, TurnWorkspace, result::Receipt};
use super::{
    Admission, Boundary, CarePhase, CareResult, ContentError, ContentHistoryCursor,
    ContentHistoryDiscovery, ContentIndex, Data, Decision, DecisionId, FlatId, Phase,
    RecoveryHolding, RecoveryRole, Settlement, Spec, Terms, TurnAccess, TurnScope,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContentEvidenceRole {
    Saved,
    Accepted,
    Discarded,
}

pub type ContentEvidenceIssue = consent::Group<FlatId, Spec, 1>;
pub type ContentEvidenceIssuer = consent::Issuer<FlatId, Spec, 1>;
pub type ContentEvidenceOffer = consent::Offer<FlatId, Spec, 1>;
pub type ContentEvidenceReceiver = consent::Target<FlatId, Spec>;
pub type ContentEvidenceConsent = consent::Consent<FlatId, Spec>;
pub type Evidence = consent::Receiver<FlatId, Spec, consent::Handle>;

/// The original declaration and its exact delivery issue. Only the live
/// receiver with that issue can supply proof for a commit.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct ContentEvidenceBinding {
    pub(super) id: DecisionId,
    pub(super) terms: Terms,
    pub(super) issue: IssueId,
}

impl ContentEvidenceBinding {
    fn spec(self) -> Spec {
        self.terms.spec(self.id.key().scope())
    }

    /// Resolve the actual receiver before looking up the Slot again. Only
    /// the check of that same binding can authorize a commit in this Turn.
    pub(super) fn resolve<'turn>(
        self,
        held: &mut TurnAccess<'turn>,
        proof: &Evidence,
        boundary: Boundary,
        stable: CarePhase,
    ) -> Result<
        impl FnOnce(&ContentIndex, &Data, Phase, CareResult) -> Admission<'turn> + use<'turn>,
        ContentError,
    > {
        let expected = self.spec();
        let permit = proof
            .resolve(held, self.issue, expected.boundary.held.flat())
            .map_err(ContentError::Pend)?;
        if permit != expected {
            return Err(ContentError::Scope);
        }
        let turn = TurnScope::new(held);
        Ok(move |index: &ContentIndex, data: &Data, phase, exit| {
            // The decision key supplies the original Flat. Checking the
            // pending record also compares the complete scoped boundary.
            let record = index.original(self.id)?;
            let expected = record.pending(self.id, boundary, data.publication)?;
            if data.pending(index.scope()) != Some(self.id) || self != expected {
                return Err(ContentError::Scope);
            }
            Data::check_stable(expected.spec(), stable)?;
            let admitted = expected.terms.action.admit(phase, data.publication)?;
            if admitted != exit {
                return Err(ContentError::Action);
            }
            Ok(Settlement {
                id: self.id,
                exit: admitted,
                _turn: turn,
            })
        })
    }
}

/// The original confirmation and evidence-delivery result. Its retention is
/// independent of the decision history and the delivered evidence data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentConfirmationReceipt {
    pub issue: IssueId,
    pub spec: Spec,
    pub decision: DecisionId,
    pub evidence: ReceiveId,
}

// The receiver's identity belongs only to the original confirmation.
// Its evidence binding can be read even after the decision was forgotten.
type Saved = (ContentEvidenceBinding, ReceiveId);

impl ContentConfirmationReceipt {
    fn from_saved((binding, evidence): Saved) -> Self {
        Self {
            issue: binding.issue,
            spec: binding.spec(),
            decision: binding.id,
            evidence,
        }
    }
}

/// Prepaid receipt storage for one original confirmation request.
pub type ContentConfirmation = Receipt<Saved>;

impl ContentConfirmation {
    /// The trusted receipt owner may recover the result by exact issue.
    pub fn observe(&self, issue: IssueId) -> Result<Option<ContentConfirmationReceipt>, Error> {
        self.inspect(|saved| {
            saved
                .copied()
                .filter(|(binding, _)| binding.issue == issue)
                .map(ContentConfirmationReceipt::from_saved)
        })
    }

    /// Return only this receipt position. This neither cancels the decision
    /// nor releases the delivered evidence's real data.
    pub fn acknowledge(&self, receipt: ContentConfirmationReceipt) -> Result<(), Error> {
        self.acknowledge_if(Error::Gone, |saved| {
            ContentConfirmationReceipt::from_saved(*saved) == receipt
        })
    }

    fn original(
        saved: Option<Saved>,
        issue: IssueId,
        spec: Spec,
        evidence: ReceiveId,
    ) -> Result<Option<ContentConfirmationReceipt>, Error> {
        let saved = saved.map(ContentConfirmationReceipt::from_saved);
        if saved.is_some_and(|saved| {
            saved.issue != issue || saved.spec != spec || saved.evidence != evidence
        }) {
            return Err(Error::Conflict);
        }
        Ok(saved)
    }
}

impl Flat {
    /// Offer precisely the evidence role that would result from this source's
    /// declaration. Actual confirmation revalidates the source and Cell.
    pub fn offer_content_evidence(
        &self,
        authority: &RecoveryHolding,
        spec: Spec,
        issuer: &ContentEvidenceIssuer,
        mode: TurnMode,
    ) -> Result<ContentEvidenceOffer, Error> {
        if spec.boundary.held.flat() != self.id {
            return Err(Error::Scope);
        }
        let role = spec.action.authority();
        self.check_recovery_role(authority, role, self.recovery_extent(), mode)?;
        Ok(issuer.offer(self.id, [spec], IssueSeal(()))?)
    }

    /// Confirm the actual source's accepted declaration, not merely possibly
    /// initialized bytes. The consent group, the original decision and its resident
    /// request receipt become visible in one joint Turn.
    pub fn confirm_content(
        &self,
        authority: &RecoveryHolding,
        spec: Spec,
        issuer: &ContentEvidenceIssuer,
        offer: ContentEvidenceOffer,
        accepted: ContentEvidenceConsent,
        receipt: &'static ContentConfirmation,
        mode: TurnMode,
    ) -> Result<ContentConfirmationReceipt, Error> {
        let boundary = spec.boundary;
        if spec.boundary.held.flat() != self.id {
            return Err(Error::Scope);
        }
        let role = spec.action.authority();
        let issue = offer.id();
        let evidence = accepted.id();
        let replay = || -> Result<Option<ContentConfirmationReceipt>, Error> {
            let original = receipt.inspect(|saved| {
                ContentConfirmation::original(saved.copied(), issue, spec, evidence)
            })??;
            if original.is_some() {
                self.check_recovery_role(authority, role, self.recovery_extent(), mode)?;
                // Replays need the same issuer, even after it acknowledged
                // this offer and reused its position for another generation.
                issuer.check_owner(offer)?;
            }
            Ok(original)
        };
        if let Some(original) = replay()? {
            return Ok(original);
        }
        let cell = match self.reference(boundary.held) {
            Ok(cell) => cell,
            Err(error) => return replay()?.ok_or(error),
        };
        let mut workspace = TurnWorkspace::<{ 6 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.id.storage().plan(&mut plan);
        cell.slot().plan(&mut plan);
        authority.plan(&mut plan)?;
        receipt.plan(&mut plan);
        issuer.plan(offer, &[accepted], &mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(held, authority, role, self.recovery_extent())?;
            if let Some(original) =
                ContentConfirmation::original(receipt.saved(held).copied(), issue, spec, evidence)?
            {
                return Ok(original);
            }
            let turn = crate::basis::hold::TurnScope::new(held);
            let stable = cell.maintenance_phase(held, boundary.maintenance)?;
            let state = self.locked(held)?;
            if state.original(boundary.held)?.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            let (index, data) = state.decisions_and_data(boundary.held)?;
            let preparation =
                data.plan_prepare(index, turn, boundary.held, state.phase(), stable, spec)?;
            let origin = state.source()?.origin;
            let issue_plan = issuer.preflight(held, offer, self.id, [spec], [accepted])?;
            let (_, result) =
                issue_plan.publish(held, origin, IssueSeal(()), |held, issue, _| {
                    let state = self.locked(held).expect("preflighted content owner");
                    let (index, data) = state
                        .decisions_and_data_mut(boundary.held)
                        .expect("preflighted content and Slot");
                    let binding =
                        data.publish_prepared(index, turn, boundary.held, preparation, issue);
                    let saved = (binding, evidence);
                    ContentConfirmationReceipt::from_saved(*receipt.publish(held, saved))
                })?;
            Ok(result)
        })?
    }

    /// Every history operation rechecks the actual grant and original Flat.
    /// A retained outcome can outlive both the Slot and the confirmation.
    fn with_content_history<R>(
        &self,
        authority: &RecoveryHolding,
        mode: TurnMode,
        operation: impl FnOnce(&mut State) -> Result<R, Error>,
    ) -> Result<R, Error> {
        let mut workspace = TurnWorkspace::<{ 1 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        self.id.storage().plan(&mut plan);
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(
                held,
                authority,
                RecoveryRole::ContentHistory,
                self.recovery_extent(),
            )?;
            operation(self.locked(held)?)
        })?
    }

    /// Read independently authorized original decision history after its
    /// active Slot and the original confirmation receipt have settled.
    pub fn inspect_content(
        &self,
        authority: &RecoveryHolding,
        decision: DecisionId,
        mode: TurnMode,
    ) -> Result<Decision, Error> {
        self.with_content_history(authority, mode, |state| {
            Ok(state.content_index()?.inspect(decision, state.phase())?)
        })
    }

    /// Discover original decision records without a confirmation receipt or
    /// a decision ID. Each call examines up to sixteen prepaid slots. Start
    /// with None. Found and More advance the cursor. End resets it, and
    /// rejection leaves it intact. Restart after concurrent publication or
    /// acknowledgment to see new generations. Acknowledgment still matches
    /// the exact terminal result under its own authorization.
    pub fn discover_content_history(
        &self,
        authority: &RecoveryHolding,
        cursor: &mut Option<ContentHistoryCursor>,
        budget: NonZeroUsize,
        mode: TurnMode,
    ) -> Result<ContentHistoryDiscovery, Error> {
        self.with_content_history(authority, mode, |state| {
            Ok(state
                .content_index()?
                .discover(cursor, budget, state.phase())?)
        })
    }

    /// Acknowledge only the exact already observed terminal decision.
    pub fn acknowledge_content(
        &self,
        authority: &RecoveryHolding,
        expected: Decision,
        mode: TurnMode,
    ) -> Result<(), Error> {
        self.with_content_history(authority, mode, |state| {
            let phase = state.phase();
            // Only a lazily cancelled opening may need the original Slot.
            if let Some(at) = state.content_index_mut()?.acknowledge(expected, phase)?
                && let Ok(original) = state.original_mut(at)
                && let Some(data) = original.data_mut()
            {
                data.forget(at.flat(), expected.id);
            }
            Ok(())
        })
    }
}
