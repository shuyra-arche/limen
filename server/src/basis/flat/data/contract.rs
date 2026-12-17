//! Trusted Recoverable Flat first publication and exact independently held roles.

use limen_treaty::model::{PageOffset, PageRange};

use super::super::{
    Error, Flat, FlatId, HeldAt, Phase, State, TurnAccess, TurnMode, TurnWorkspace,
};
use super::{Data, index::ContentIndex};
use crate::basis::cage::consent::{self, IssueId, RECEIPT_PINS, RECEIPT_TURNS};
use crate::basis::pend::RootRef;

pub const RECOVERY_ROLE_COUNT: usize = 10;
pub(in crate::basis::flat) const DELETE_POSITION: usize = RECOVERY_ROLE_COUNT - 1;

/// Separate roles of a single exact Recoverable instance. Each initial role
/// occupies an independently consented and revocable receiver position.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryRole {
    ContentAuthority {
        discard: bool,
    },
    /// Independent content authority limited to reading and acknowledging
    /// original decision history for this same source.
    ContentHistory,
    RecoverySource,
    CurrentMaintain,
    CurrentRelease,
    SettlementMaintain,
    SettlementRelease,
    Select,
    CandidateHold,
    Delete,
}

pub(super) const ROLES: [RecoveryRole; RECOVERY_ROLE_COUNT] = [
    RecoveryRole::ContentAuthority { discard: false },
    RecoveryRole::RecoverySource,
    RecoveryRole::CurrentMaintain,
    RecoveryRole::CurrentRelease,
    RecoveryRole::SettlementMaintain,
    RecoveryRole::SettlementRelease,
    RecoveryRole::Select,
    RecoveryRole::CandidateHold,
    RecoveryRole::ContentHistory,
    RecoveryRole::Delete,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RecoveryPermit {
    pub(super) flat: FlatId,
    pub(super) extent: PageRange,
    pub(super) role: RecoveryRole,
}

impl RecoveryPermit {
    pub fn role(self) -> RecoveryRole {
        self.role
    }

    pub(super) fn role_in(self, flat: FlatId, range: PageRange) -> Result<RecoveryRole, Error> {
        if self.flat != flat || !self.extent.covers(range) {
            return Err(Error::Scope);
        }
        Ok(self.role)
    }
}

impl RecoveryRole {
    pub(super) fn check(
        self,
        held: &mut TurnAccess<'_>,
        authority: &RecoveryHolding,
        issue: IssueId,
        flat: FlatId,
        range: PageRange,
    ) -> Result<(), Error> {
        let actual = authority.resolve(held, issue, flat)?.role_in(flat, range)?;
        if !actual.includes(self) {
            return Err(Error::Scope);
        }
        Ok(())
    }

    /// Content authority includes history. Discard requires an explicit grant.
    fn includes(self, required: Self) -> bool {
        self == required
            || matches!(
                (self, required),
                (
                    Self::ContentAuthority { discard: true },
                    Self::ContentAuthority { discard: false }
                ) | (Self::ContentAuthority { .. }, Self::ContentHistory)
            )
    }
}

pub type RecoveryIssue = consent::Group<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryIssuer = consent::Issuer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryOffer = consent::Offer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryReceiver = consent::Target<FlatId, RecoveryPermit>;
pub type RecoveryConsent = consent::Consent<FlatId, RecoveryPermit>;
pub type RecoveryHolding = consent::Receiver<FlatId, RecoveryPermit, consent::Handle>;
pub type RecoveryReference =
    consent::Receiver<FlatId, RecoveryPermit, consent::Handle<crate::basis::pend::Observe>>;

/// The original source's jointly published grants and their prepaid history.
/// Releasing a role, acknowledging a result or unbinding the Span preserves
/// the source of the remaining coordinates for the whole Flat generation.
pub(in crate::basis::flat) struct Source {
    pub(super) origin: RootRef,
    pub(super) issue: IssueId,
    pub(super) decisions: ContentIndex,
    pub(super) span: Option<crate::basis::nest::SpanLocator>,
}

impl Source {
    pub(in crate::basis::flat) fn settled(&self) -> bool {
        self.span.is_none() && self.decisions.is_empty()
    }
}

impl State {
    pub(in crate::basis::flat) fn source(&self) -> Result<&Source, Error> {
        self.instance()?.source.as_ref().ok_or(Error::Scope)
    }

    pub(super) fn source_mut(&mut self) -> Result<&mut Source, Error> {
        self.instance_mut()?.source.as_mut().ok_or(Error::Scope)
    }

    pub(super) fn content_index(&self) -> Result<&ContentIndex, Error> {
        Ok(&self.source()?.decisions)
    }

    pub(super) fn content_index_mut(&mut self) -> Result<&mut ContentIndex, Error> {
        Ok(&mut self.source_mut()?.decisions)
    }

    pub(in crate::basis::flat) fn decisions_and_data(
        &self,
        expected: HeldAt,
    ) -> Result<(&ContentIndex, &Data), Error> {
        let index = self.content_index()?;
        let data = self.original(expected)?.data().ok_or(Error::Scope)?;
        Ok((index, data))
    }

    pub(super) fn decisions_and_data_mut(
        &mut self,
        expected: HeldAt,
    ) -> Result<(&mut ContentIndex, &mut Data), Error> {
        self.check_slot_scope(expected)?;
        let instance = self.instance.as_mut().ok_or(Error::Gone)?;
        let source = instance.source.as_mut().ok_or(Error::Scope)?;
        let slot = expected.lookup_mut(&mut self.slots)?;
        Ok((&mut source.decisions, slot.data_mut().ok_or(Error::Scope)?))
    }
}

impl Flat {
    pub(super) fn recovery_extent(&self) -> PageRange {
        PageOffset::new(0)
            .range(limen_treaty::model::PageCount::new(self.pages.get()))
            .expect("published nonempty Flat")
    }

    /// Resolve the actual instance's recorded issue. Callers must never
    /// substitute an IssueId supplied by a request or by a claimed role.
    pub(in crate::basis) fn recovery_issue_locked(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<IssueId, Error> {
        Ok(self.locked(held)?.source()?.issue)
    }

    pub(in crate::basis) fn check_recovery_role_locked(
        &self,
        held: &mut TurnAccess<'_>,
        authority: &RecoveryHolding,
        role: RecoveryRole,
        range: PageRange,
    ) -> Result<IssueId, Error> {
        let issue = self.recovery_issue_locked(held)?;
        role.check(held, authority, issue, self.id, range)?;
        Ok(issue)
    }

    pub(in crate::basis::flat) fn check_recovery_reference_locked(
        &self,
        held: &mut TurnAccess<'_>,
        authority: &RecoveryReference,
        role: RecoveryRole,
        range: PageRange,
    ) -> Result<IssueId, Error> {
        let issue = self.recovery_issue_locked(held)?;
        let extent = self.recovery_extent();
        if !extent.covers(range) {
            return Err(Error::Scope);
        }
        authority.validate_permit(
            held,
            issue,
            self.id,
            RecoveryPermit {
                flat: self.id,
                extent,
                role,
            },
        )?;
        Ok(issue)
    }

    pub(in crate::basis::flat) fn check_recovery_maintenance_access_locked(
        &self,
        held: &mut TurnAccess<'_>,
        expected: HeldAt,
        authority: &RecoveryHolding,
        declared_issue: IssueId,
    ) -> Result<(), Error> {
        let issue = self.recovery_issue_locked(held)?;
        if issue != declared_issue {
            return Err(Error::Scope);
        }
        let permit = authority.resolve(held, issue, self.id)?;
        let state = self.locked(held)?;
        let slot = state.original(expected)?;
        if !slot.recoverable() {
            return Err(Error::Scope);
        }
        let content = slot.publication(expected.flat());
        let role = permit.role_in(self.id, slot.range)?;
        match (state.phase(), role, content) {
            (
                Phase::Living,
                RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain,
                _,
            ) => Ok(()),
            (Phase::Retiring, RecoveryRole::SettlementMaintain, Some(_)) => Ok(()),
            (Phase::Retiring, _, _) => Err(Error::Shut),
            _ => Err(Error::Scope),
        }
    }

    /// Trusted observation of the exact role. Resource operations must
    /// independently recheck it in their own joint publication Turn.
    pub fn check_recovery_role(
        &self,
        authority: &RecoveryHolding,
        role: RecoveryRole,
        range: PageRange,
        mode: TurnMode,
    ) -> Result<(), Error> {
        let mut workspace = TurnWorkspace::<{ 1 + RECEIPT_TURNS }>::new();
        let mut pins = [const { None }; RECEIPT_PINS];
        let mut plan = workspace.plan_with_pins(&mut pins);
        plan.insert(&self.slot.state).expect("original Flat slot");
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(held, authority, role, range)
                .map(|_| ())
        })?
    }
}
