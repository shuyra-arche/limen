//! Content decisions from a real Recoverable Flat's source authority.

use core::num::NonZeroUsize;
use limen_treaty::model::{PageOffset, PageRange};

use crate::basis::pend::first_issue::{IssueId, RECEIPT_PINS, RECEIPT_TURNS, ReceiveId};

use super::super::{Error, Flat, TurnAccess, TurnLock, TurnMode, TurnWorkspace};
use super::{
    ContentAction, ContentDecision, ContentDecisionId, ContentEvidenceConsent,
    ContentEvidenceIssuer, ContentEvidenceOffer, ContentEvidencePermit, ContentHistoryCursor,
    ContentHistoryDiscovery, ContentSpec, RecoveryHolding, RecoveryRole,
};

/// The original confirmation and evidence-delivery result. Its retention is
/// independent of the decision history and the delivered evidence holding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContentConfirmationReceipt {
    pub issue: IssueId,
    pub spec: ContentSpec,
    pub decision: ContentDecisionId,
    pub evidence: ReceiveId,
}

/// Prepaid receipt storage for one original confirmation request.
pub struct ContentConfirmation(TurnLock<Option<ContentConfirmationReceipt>>);

impl ContentConfirmation {
    pub const fn new() -> Self {
        Self(TurnLock::new(None))
    }

    /// The trusted receipt owner may recover the result by exact issue.
    pub fn observe(&self, issue: IssueId) -> Result<Option<ContentConfirmationReceipt>, Error> {
        Ok(self
            .0
            .acquire(|result| result.filter(|result| result.issue == issue))?)
    }

    /// Return only this receipt position. This neither cancels the decision
    /// nor releases the delivered evidence's real holding.
    pub fn acknowledge(&self, receipt: ContentConfirmationReceipt) -> Result<(), Error> {
        self.0.acquire(|result| {
            if *result != Some(receipt) {
                return Err(Error::Gone);
            }
            *result = None;
            Ok(())
        })?
    }

    fn original(
        saved: Option<ContentConfirmationReceipt>,
        issue: IssueId,
        spec: ContentSpec,
        evidence: ReceiveId,
    ) -> Result<Option<ContentConfirmationReceipt>, Error> {
        if saved.is_some_and(|saved| {
            saved.issue != issue || saved.spec != spec || saved.evidence != evidence
        }) {
            return Err(Error::Conflict);
        }
        Ok(saved)
    }

    fn locked<'a>(
        &'a self,
        held: &'a mut TurnAccess<'_>,
    ) -> &'a mut Option<ContentConfirmationReceipt> {
        held.access(&self.0).expect("original content receipt")
    }
}

impl Default for ContentConfirmation {
    fn default() -> Self {
        Self::new()
    }
}

impl Flat {
    fn content_extent(&self) -> PageRange {
        PageRange::new(PageOffset::new(0), PageOffset::new(self.pages.get()))
            .expect("published recoverable Flat has an extent")
    }

    /// Offer precisely the evidence role that would result from this source's
    /// declaration. Actual confirmation revalidates the source and Cell.
    pub fn offer_content_evidence(
        &self,
        authority: &RecoveryHolding,
        spec: ContentSpec,
        issuer: &ContentEvidenceIssuer,
        mode: TurnMode,
    ) -> Result<ContentEvidenceOffer, Error> {
        let (source, terms) = ContentEvidencePermit::terms(spec);
        if source != self.id {
            return Err(Error::Scope);
        }
        let role = content_authority(spec.action);
        self.check_recovery_role(authority, role, self.content_extent(), mode)?;
        Ok(issuer.offer(source, terms)?)
    }

    /// Confirm the actual source's accepted declaration, not merely possibly
    /// initialized bytes. FirstIssue, the original decision and its resident
    /// request receipt become visible in one joint Turn.
    pub fn confirm_content(
        &self,
        authority: &RecoveryHolding,
        spec: ContentSpec,
        issuer: &ContentEvidenceIssuer,
        offer: ContentEvidenceOffer,
        accepted: ContentEvidenceConsent,
        receipt: &'static ContentConfirmation,
        mode: TurnMode,
    ) -> Result<ContentConfirmationReceipt, Error> {
        let boundary = spec.boundary;
        let (source, terms) = ContentEvidencePermit::terms(spec);
        if source != self.id {
            return Err(Error::Scope);
        }
        let role = content_authority(spec.action);
        let issue = offer.id();
        let evidence = accepted.id();
        let replay = || -> Result<Option<ContentConfirmationReceipt>, Error> {
            let original = receipt
                .0
                .acquire(|saved| ContentConfirmation::original(*saved, issue, spec, evidence))??;
            if original.is_some() {
                self.check_recovery_role(authority, role, self.content_extent(), mode)?;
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
        plan.insert(&self.slot.state)
            .expect("original recoverable Flat");
        cell.slot().plan(&mut plan);
        authority.plan(&mut plan)?;
        plan.insert(&receipt.0).expect("original content receipt");
        issuer.plan(offer, &[accepted], &mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(held, authority, role, self.content_extent())?;
            if let Some(original) =
                ContentConfirmation::original(*receipt.locked(held), issue, spec, evidence)?
            {
                return Ok(original);
            }
            let turn = crate::basis::flat::FlatTurn::new(held);
            let stable = cell.maintenance_phase(held, boundary.maintenance)?;
            let state = self.locked(held)?;
            if state.original(boundary.held)?.cell.id() != cell.id() {
                return Err(Error::Scope);
            }
            let (content, holding) = state.content_and_holding(boundary.held)?;
            let preparation =
                content.plan_prepare(turn, boundary.held, holding, state.phase(), stable, spec)?;
            let origin = self.locked(held)?.recovery_contract()?.origin;
            origin.issue_with(held, |held| {
                let issue_plan = issuer.preflight(held, offer, source, terms, [accepted])?;
                let (_, result) = issue_plan.publish(Some(origin), |held, issue, [grant]| {
                    let state = self.locked(held).expect("preflighted content owner");
                    let (content, holding) = state
                        .content_and_holding_mut(boundary.held)
                        .expect("preflighted content and Holding");
                    let decision =
                        content.publish_prepared(turn, boundary.held, holding, preparation, issue);
                    let result = ContentConfirmationReceipt {
                        issue,
                        spec,
                        decision,
                        evidence,
                    };
                    *receipt.locked(held) = Some(result);
                    (grant, result)
                });
                Ok(result)
            })
        })?
    }

    /// Read independently authorized original decision history after its
    /// active Holding and the original confirmation receipt have settled.
    pub fn inspect_content(
        &self,
        authority: &RecoveryHolding,
        decision: ContentDecisionId,
        mode: TurnMode,
    ) -> Result<ContentDecision, Error> {
        let mut workspace = TurnWorkspace::<{ 1 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state)
            .expect("original recoverable Flat");
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(
                held,
                authority,
                RecoveryRole::ContentHistory,
                self.content_extent(),
            )?;
            let state = self.locked(held)?;
            Ok(state.content_index()?.inspect(decision, state.phase())?)
        })?
    }

    /// Discover original decision records without a confirmation receipt or
    /// a decision ID. Each call examines up to sixteen prepaid slots. Restart
    /// after concurrent publication or acknowledgment to see new generations.
    /// The ordinary acknowledgment path still matches an exact terminal result.
    pub fn discover_content_history(
        &self,
        authority: &RecoveryHolding,
        cursor: Option<ContentHistoryCursor>,
        budget: NonZeroUsize,
        mode: TurnMode,
    ) -> Result<ContentHistoryDiscovery, Error> {
        let mut workspace = TurnWorkspace::<{ 1 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state)
            .expect("original recoverable Flat");
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(
                held,
                authority,
                RecoveryRole::ContentHistory,
                self.content_extent(),
            )?;
            let state = self.locked(held)?;
            Ok(state
                .content_index()?
                .discover(cursor, budget, state.phase())?)
        })?
    }

    /// Acknowledge only the exact already observed terminal decision.
    pub fn acknowledge_content(
        &self,
        authority: &RecoveryHolding,
        expected: ContentDecision,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<{ 1 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state)
            .expect("original recoverable Flat");
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(
                held,
                authority,
                RecoveryRole::ContentHistory,
                self.content_extent(),
            )?;
            let state = self.locked(held)?;
            let phase = state.phase();
            state.content_index_mut()?.acknowledge(expected, phase)?;
            // A cancelled opening decision may still name an original live
            // Holding. Detach only its exact link, not a newer decision or
            // the independently retained current publication.
            if let Ok(original) = state.original_mut(expected.spec.boundary.held) {
                original
                    .content
                    .as_mut()
                    .expect("original Recoverable Holding")
                    .forget(expected.id);
            }
            Ok(())
        })?
    }
}

fn content_authority(action: ContentAction) -> RecoveryRole {
    RecoveryRole::ContentAuthority {
        discard: action == ContentAction::Discard,
    }
}
