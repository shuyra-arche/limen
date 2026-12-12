//! Trusted Recoverable Flat first publication and exact independently held roles.

use limen_treaty::model::{PageOffset, PageRange};

use super::super::{
    Contract, Error, Flat, FlatId, FlatRetirement, HeldAt, Phase, State, TurnAccess, TurnMode,
    TurnWorkspace,
};
use super::{Data, Residence, index::ContentIndex};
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

    pub(super) fn for_settlement_release(flat: FlatId, extent: PageRange) -> Self {
        Self {
            flat,
            extent,
            role: RecoveryRole::SettlementRelease,
        }
    }
}

pub type RecoveryIssue = consent::OfferSlot<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryIssuer = consent::Issuer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryOffer = consent::Offer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryReceiver = consent::ConsentSlot<FlatId, RecoveryPermit>;
pub type RecoveryConsent = consent::Consent<FlatId, RecoveryPermit>;
pub type RecoveryHolding = consent::Holding<FlatId, RecoveryPermit>;
pub type RecoveryReference = consent::Reference<FlatId, RecoveryPermit>;

pub(in crate::basis::flat) struct RecoveryContract {
    pub(in crate::basis::flat) origin: RootRef,
    pub(in crate::basis::flat) issue: IssueId,
    pub(in crate::basis::flat) content: ContentIndex,
    pub(in crate::basis::flat) retirement: &'static FlatRetirement,
    pub(in crate::basis::flat) span: Option<crate::basis::nest::SpanLocator>,
}

impl State {
    pub(in crate::basis::flat) fn recovery_contract(&self) -> Result<&RecoveryContract, Error> {
        match &self.instance()?.contract {
            Contract::Recoverable(contract) => Ok(contract),
            Contract::Ordinary => Err(Error::Scope),
        }
    }

    pub(in crate::basis::flat) fn recovery_contract_mut(
        &mut self,
    ) -> Result<&mut RecoveryContract, Error> {
        match &mut self.instance_mut()?.contract {
            Contract::Recoverable(contract) => Ok(contract),
            Contract::Ordinary => Err(Error::Scope),
        }
    }

    pub(super) fn content_index(&self) -> Result<&ContentIndex, Error> {
        Ok(&self.recovery_contract()?.content)
    }

    pub(super) fn content_index_mut(&mut self) -> Result<&mut ContentIndex, Error> {
        Ok(&mut self.recovery_contract_mut()?.content)
    }

    pub(in crate::basis::flat) fn content_and_holding(
        &self,
        expected: HeldAt,
    ) -> Result<(&ContentIndex, &Data), Error> {
        let content = self.content_index()?;
        let holding = self.original(expected)?.data().ok_or(Error::Scope)?;
        Ok((content, holding))
    }

    pub(super) fn content_and_holding_mut(
        &mut self,
        expected: HeldAt,
    ) -> Result<(&mut ContentIndex, &mut Data), Error> {
        self.check_holding_scope(expected)?;
        let instance = self.instance.as_mut().ok_or(Error::Gone)?;
        let Contract::Recoverable(contract) = &mut instance.contract else {
            return Err(Error::Scope);
        };
        let holding = self.holdings.original_mut(expected)?;
        Ok((
            &mut contract.content,
            holding.data_mut().ok_or(Error::Scope)?,
        ))
    }

    pub(in crate::basis::flat) fn recovery_return(&self) -> Result<&'static FlatRetirement, Error> {
        Ok(self.recovery_contract()?.retirement)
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
        Ok(self.locked(held)?.recovery_contract()?.issue)
    }

    pub(in crate::basis) fn check_recovery_role_locked(
        &self,
        held: &mut TurnAccess<'_>,
        authority: &RecoveryHolding,
        role: RecoveryRole,
        range: PageRange,
    ) -> Result<IssueId, Error> {
        let issue = self.recovery_issue_locked(held)?;
        let permit = authority.resolve(held, issue, self.id)?;
        let sufficient = permit.role == role
            || matches!(
                (permit.role, role),
                (
                    RecoveryRole::ContentAuthority { discard: true },
                    RecoveryRole::ContentAuthority { discard: false }
                ) | (
                    RecoveryRole::ContentAuthority { .. },
                    RecoveryRole::ContentHistory
                )
            );
        if permit.flat != self.id || !sufficient || !permit.extent.covers(range) {
            return Err(Error::Scope);
        }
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
        let holding = state.original(expected)?;
        let content = holding.residence().ok_or(Error::Scope)?;
        if permit.flat != self.id || !permit.extent.covers(holding.range) {
            return Err(Error::Scope);
        }
        match (state.phase(), permit.role, content) {
            (
                Phase::Living,
                RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain,
                _,
            ) => Ok(()),
            (Phase::Retiring, RecoveryRole::SettlementMaintain, Residence::Resident(_)) => Ok(()),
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
