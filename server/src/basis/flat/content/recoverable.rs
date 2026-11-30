//! Trusted Recoverable Flat first publication and exact independently held roles.

use limen_treaty::model::{PageCount, PageOffset, PageRange, PageSize};

use super::super::{
    Error, Flat, FlatDelete, FlatId, FlatRetirement, FlatSlot, HeldAt, Phase, State, TurnAccess,
    TurnLock, TurnMode, TurnWorkspace,
};
use super::{ContentDisposition, ContentHolding, ContentIndex, ContentStorage};
use crate::basis::pend::first_issue::{self, IssueId, ReceiveId};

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

const ROLES: [RecoveryRole; RECOVERY_ROLE_COUNT] = [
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
    flat: FlatId,
    extent: PageRange,
    role: RecoveryRole,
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

pub type RecoveryIssue = first_issue::FirstIssue<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryIssuer = first_issue::Issuer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryOffer = first_issue::Offer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryReceiver = first_issue::FirstReceiver<FlatId, RecoveryPermit>;
pub type RecoveryConsent = first_issue::Consent<FlatId, RecoveryPermit>;
pub type RecoveryHolding = first_issue::Holding<FlatId, RecoveryPermit>;
pub type RecoveryReference = first_issue::Reference<FlatId, RecoveryPermit>;

pub(in crate::basis::flat) enum Disposition {
    Ordinary,
    Recoverable {
        issue: IssueId,
        content: ContentIndex,
        retirement: &'static FlatRetirement,
    },
}

/// Prepaid private metadata for one exact upcoming generation. It remains
/// here on any failed group admission. An ordinary constructor may win the
/// still-unpublished slot, in which case this offer can never name later
/// generations automatically.
pub struct RecoverableConstruction {
    flat: Flat,
    extent: PageRange,
    allow_discard: bool,
    content: TurnLock<Option<ContentIndex>>,
}

impl FlatSlot {
    pub fn prepare_recoverable<const CAPACITY: usize>(
        &'static self,
        pages: PageCount,
        granule: PageSize,
        allow_discard: bool,
        storage: &'static mut ContentStorage<CAPACITY>,
    ) -> Result<RecoverableConstruction, (Error, &'static mut ContentStorage<CAPACITY>)> {
        // The first Recoverable profile is one independently mappable base
        // page, using the repository's actual 4 KiB Internal Nest leaves.
        if granule.get() != 4096 || CAPACITY == 0 || u32::try_from(CAPACITY - 1).is_err() {
            return Err((Error::Scope, storage));
        }
        let Some(extent) = PageRange::new(PageOffset::new(0), PageOffset::new(pages.get())) else {
            return Err((Error::Capacity, storage));
        };
        let generation = self.state.acquire(|state| self.next_identity(state));
        let id = match generation {
            Ok(Ok(id)) => id,
            Ok(Err(error)) => return Err((error, storage)),
            Err(error) => return Err((error.into(), storage)),
        };
        let content = ContentIndex::new(id, storage).expect("preflighted new content storage");
        Ok(RecoverableConstruction {
            flat: Flat {
                id,
                pages,
                granule,
                slot: self,
            },
            extent,
            allow_discard,
            content: TurnLock::new(Some(content)),
        })
    }
}

impl RecoverableConstruction {
    pub fn id(&self) -> FlatId {
        self.flat.id
    }

    fn terms(&self) -> [RecoveryPermit; RECOVERY_ROLE_COUNT] {
        ROLES.map(|role| {
            let role = match role {
                RecoveryRole::ContentAuthority { .. } => RecoveryRole::ContentAuthority {
                    discard: self.allow_discard,
                },
                role => role,
            };
            RecoveryPermit {
                flat: self.flat.id,
                extent: self.extent,
                role,
            }
        })
    }

    pub fn offer(&self, issuer: &RecoveryIssuer) -> Result<RecoveryOffer, Error> {
        Ok(issuer.offer(self.flat.id, self.terms())?)
    }

    /// Jointly publish the empty original instance, its actual first roots,
    /// decision storage, issuer receipt and resident DELETE work. The
    /// advancing executor must supply every real lock in this plan.
    pub fn publish(
        &self,
        issuer: &RecoveryIssuer,
        offer: RecoveryOffer,
        accepted: [RecoveryConsent; RECOVERY_ROLE_COUNT],
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<(Flat, FlatDelete, [ReceiveId; RECOVERY_ROLE_COUNT]), Error> {
        let mut workspace = TurnWorkspace::<{ RECOVERY_ROLE_COUNT + 4 }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.flat.slot.state)
            .expect("original Flat slot");
        plan.insert(&self.content)
            .expect("prepared content storage");
        retirement.plan_recovery(&mut plan);
        issuer.plan(offer, &accepted, &mut plan)?;
        plan.acquire(mode, |held| {
            let flat_slot = self.flat.slot;
            let state = held.access(&flat_slot.state).expect("original Flat slot");
            if flat_slot.next_identity(state)? != self.flat.id {
                return Err(Error::Gone);
            }
            if held
                .access(&self.content)
                .expect("prepared content storage")
                .is_none()
            {
                return Err(Error::Conflict);
            }
            retirement.preflight_recovery(held, &accepted[DELETE_POSITION])?;
            let prepared = issuer.preflight(held, offer, self.flat.id, self.terms(), accepted)?;
            let mut delete = None;
            let receipts = prepared.publish(|held, issue| {
                let content = held
                    .access(&self.content)
                    .expect("original content storage")
                    .take()
                    .expect("preflighted content storage");
                let state = held.access(&flat_slot.state).expect("original Flat slot");
                flat_slot.install(
                    state,
                    self.flat.id,
                    Disposition::Recoverable {
                        issue,
                        content,
                        retirement,
                    },
                );
                delete =
                    Some(retirement.publish_recovery(held, &self.flat, accepted[DELETE_POSITION]));
            });
            let flat = Flat {
                id: self.flat.id,
                pages: self.flat.pages,
                granule: self.flat.granule,
                slot: flat_slot,
            };
            Ok((
                flat,
                delete.expect("published original DELETE work"),
                receipts,
            ))
        })?
    }
}

impl State {
    pub(super) fn content_index(&self) -> Result<&ContentIndex, Error> {
        match &self.disposition {
            Disposition::Recoverable { content, .. } => Ok(content),
            Disposition::Ordinary => Err(Error::Scope),
        }
    }

    pub(super) fn content_index_mut(&mut self) -> Result<&mut ContentIndex, Error> {
        match &mut self.disposition {
            Disposition::Recoverable { content, .. } => Ok(content),
            Disposition::Ordinary => Err(Error::Scope),
        }
    }

    pub(in crate::basis::flat) fn content_and_holding(
        &self,
        expected: HeldAt,
    ) -> Result<(&ContentIndex, &ContentHolding), Error> {
        let content = self.content_index()?;
        let holding = self
            .original(expected)?
            .content
            .as_ref()
            .ok_or(Error::Scope)?;
        Ok((content, holding))
    }

    pub(super) fn content_and_holding_mut(
        &mut self,
        expected: HeldAt,
    ) -> Result<(&mut ContentIndex, &mut ContentHolding), Error> {
        if expected.flat != self.id || expected.flat != expected.holding.0.scope() {
            return Err(Error::Scope);
        }
        let Disposition::Recoverable { content, .. } = &mut self.disposition else {
            return Err(Error::Scope);
        };
        let holding = self
            .entries
            .get_mut(expected.holding.0)
            .filter(|holding| {
                holding.range.start() == expected.start && holding.serial == expected.holding.1
            })
            .ok_or(Error::Gone)?;
        Ok((content, holding.content.as_mut().ok_or(Error::Scope)?))
    }

    pub(in crate::basis::flat) fn recovery_return(&self) -> Result<&'static FlatRetirement, Error> {
        match self.disposition {
            Disposition::Recoverable { retirement, .. } => Ok(retirement),
            Disposition::Ordinary => Err(Error::Scope),
        }
    }
}

impl Flat {
    pub(super) fn recovery_extent(&self) -> PageRange {
        PageOffset::new(0)
            .range(self.pages)
            .expect("published nonempty Flat")
    }

    /// Resolve the actual instance's recorded issue. Callers must never
    /// substitute an IssueId supplied by a request or by a claimed role.
    pub(in crate::basis) fn recovery_issue_locked(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<IssueId, Error> {
        match self.locked(held)?.disposition {
            Disposition::Recoverable { issue, .. } => Ok(issue),
            Disposition::Ordinary => Err(Error::Scope),
        }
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
        let content = holding.content.as_ref().ok_or(Error::Scope)?;
        if permit.flat != self.id || !permit.extent.covers(holding.range) {
            return Err(Error::Scope);
        }
        match (state.phase, permit.role, content.disposition()) {
            (Phase::Open, RecoveryRole::CurrentMaintain | RecoveryRole::SettlementMaintain, _) => {
                Ok(())
            }
            (
                Phase::Shutting,
                RecoveryRole::SettlementMaintain,
                ContentDisposition::Resident(_),
            ) => Ok(()),
            (Phase::Shutting, _, _) => Err(Error::Shut),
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
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.slot.state).expect("original Flat slot");
        authority.plan(&mut plan)?;
        plan.acquire(mode, |held| {
            self.check_recovery_role_locked(held, authority, role, range)
                .map(|_| ())
        })?
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/flat/recoverable.rs"]
mod tests;
