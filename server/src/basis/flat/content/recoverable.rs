//! Trusted Recoverable Flat first publication and exact independently held roles.

use limen_treaty::model::{PageCount, PageOffset, PageRange, PageSize};

use super::super::{
    Contract, Error, Flat, FlatId, FlatRetirement, FlatSlot, HeldAt, Phase, State, TurnAccess,
    TurnLock, TurnMode, TurnWorkspace,
};
use super::{ContentDisposition, ContentHolding, ContentStorage, index::ContentIndex};
use crate::basis::cage::consent::{self, IssueId, RECEIPT_PINS, RECEIPT_TURNS, ReceiveId};
use crate::basis::{
    cage::{Directory, DirectoryAppointment, ObjectSlot},
    pend::RootRef,
};

pub(in crate::basis) struct FoundingSeal(());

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

pub type RecoveryIssue = consent::OfferSlot<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryIssuer = consent::Issuer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryOffer = consent::Offer<FlatId, RecoveryPermit, RECOVERY_ROLE_COUNT>;
pub type RecoveryReceiver = consent::ConsentSlot<FlatId, RecoveryPermit>;
pub type RecoveryConsent = consent::Consent<FlatId, RecoveryPermit>;
pub type RecoveryHolding = consent::Holding<FlatId, RecoveryPermit>;
pub type RecoveryReference = consent::Reference<FlatId, RecoveryPermit>;

/// Unique private disposition returned when this sharing cycle ends.
pub struct RecoverableObject {
    flat: Flat,
    delete: super::super::FlatDelete,
}

impl RecoverableObject {
    pub fn into_parts(self) -> (Flat, super::super::FlatDelete) {
        (self.flat, self.delete)
    }
}

pub(in crate::basis::flat) struct RecoveryContract {
    pub(in crate::basis::flat) origin: RootRef,
    pub(in crate::basis::flat) issue: IssueId,
    pub(in crate::basis::flat) content: ContentIndex,
    pub(in crate::basis::flat) retirement: &'static FlatRetirement,
    pub(in crate::basis::flat) span: Option<crate::basis::nest::SpanId>,
}

/// Prepaid private metadata for one exact upcoming generation. It remains
/// here on any failed group admission. An ordinary constructor may win the
/// still-unpublished slot, in which case this offer can never name later
/// generations automatically.
pub struct RecoverableConstruction<const CAPACITY: usize> {
    home: DirectoryAppointment,
    object: &'static ObjectSlot<RecoverableObject>,
    flat: Flat,
    extent: PageRange,
    allow_discard: bool,
    content: TurnLock<ConstructionState<CAPACITY>>,
}

enum ConstructionState<const CAPACITY: usize> {
    Private {
        storage: &'static mut ContentStorage<CAPACITY>,
        offer: Option<RecoveryOffer>,
    },
    Published(IssueId),
}

impl FlatSlot {
    pub fn prepare_recoverable<const CAPACITY: usize>(
        &'static self,
        home: Directory<'_>,
        object: &'static ObjectSlot<RecoverableObject>,
        pages: PageCount,
        granule: PageSize,
        allow_discard: bool,
        storage: &'static mut ContentStorage<CAPACITY>,
    ) -> Result<RecoverableConstruction<CAPACITY>, (Error, &'static mut ContentStorage<CAPACITY>)>
    {
        // Candidate admission checks the exact Cell length and alignment against this
        // Flat's content unit. Each mapping consumer separately admits its native leaf.
        if CAPACITY == 0 || u32::try_from(CAPACITY - 1).is_err() {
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
        Ok(RecoverableConstruction {
            home: home.appoint(),
            object,
            flat: Flat {
                id,
                pages,
                granule,
                slot: self,
            },
            extent,
            allow_discard,
            content: TurnLock::new(ConstructionState::Private {
                storage,
                offer: None,
            }),
        })
    }
}

impl<const CAPACITY: usize> RecoverableConstruction<CAPACITY> {
    /// Withdraw the private material. Previously returned offers and consents stay
    /// in their owners' positions, but cannot publish this or another construction.
    /// After commit the constructor retains only its original delivery history.
    pub fn into_storage(mut self) -> Result<&'static mut ContentStorage<CAPACITY>, Self> {
        if matches!(self.content.get_mut(), ConstructionState::Published(_)) {
            return Err(self);
        }
        match self.content.into_inner() {
            ConstructionState::Private { storage, .. } => Ok(storage),
            ConstructionState::Published(_) => unreachable!("exclusively checked private supply"),
        }
    }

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
        let previous = self.content.acquire(|state| match state {
            ConstructionState::Private { offer, .. } => Ok(*offer),
            ConstructionState::Published(_) => Err(Error::Conflict),
        })??;
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        plan.insert(&self.content).expect("private construction");
        issuer.plan_offer(&mut plan)?;
        if let Some(original) = previous {
            original.plan_record(&mut plan)?;
        }
        plan.acquire(TurnMode::Fast, |held| {
            let ConstructionState::Private { offer: current, .. } =
                held.access(&self.content).expect("private construction")
            else {
                return Err(Error::Conflict);
            };
            if current.map(|o| o.id()) != previous.map(|o| o.id()) {
                return Err(Error::Conflict);
            }
            if let Some(original) = previous
                && original.pending(held)?
            {
                issuer.check_owner(original)?;
                return Ok(original);
            }
            let offer = issuer.begin_offer_locked(held, self.flat.id, self.terms())?;
            let ConstructionState::Private { offer: current, .. } =
                held.access(&self.content).expect("private construction")
            else {
                unreachable!("protected private construction")
            };
            *current = Some(offer);
            Ok(offer)
        })?
    }

    /// Jointly publish the empty original instance, its actual first roots,
    /// decision storage, issuer receipt and resident DELETE work. The
    /// advancing executor must supply every real lock in this plan. Exact
    /// retries read the original receipt group until the issuer acknowledges
    /// it. The independent retirement owner recovers the Flat and DELETE
    /// qualification from its own position.
    pub fn publish(
        &self,
        issuer: &RecoveryIssuer,
        offer: RecoveryOffer,
        accepted: [RecoveryConsent; RECOVERY_ROLE_COUNT],
        retirement: &'static FlatRetirement,
        mode: TurnMode,
    ) -> Result<[ReceiveId; RECOVERY_ROLE_COUNT], Error> {
        let mut history = TurnWorkspace::<2>::new();
        let mut plan = history.plan();
        plan.insert(&self.content).expect("constructor history");
        issuer.plan_history(offer, &mut plan)?;
        if let Some(receipts) = plan.acquire(mode, |held| {
            self.replay(held, issuer, offer, &accepted, retirement)
        })?? {
            return Ok(receipts);
        }
        let mut workspace = TurnWorkspace::<{ RECOVERY_ROLE_COUNT + 9 }>::new();
        let mut plan = workspace.plan();
        plan.insert(&self.flat.slot.state)
            .expect("original Flat slot");
        plan.insert(&self.content)
            .expect("prepared content storage");
        let home = self.home.directory();
        self.object.plan_publication(home, &mut plan);
        retirement.plan_recovery(&mut plan);
        issuer.plan(offer, &accepted, &mut plan)?;
        plan.acquire(mode, |held| {
            if let Some(receipts) = self.replay(held, issuer, offer, &accepted, retirement)? {
                return Ok(receipts);
            }
            let flat_slot = self.flat.slot;
            let state = held.access(&flat_slot.state).expect("original Flat slot");
            if flat_slot.next_identity(state)? != self.flat.id {
                return Err(Error::Gone);
            }
            retirement.preflight_recovery(held, &accepted[DELETE_POSITION])?;
            let issue = offer.id();
            let (_, receipts) = self.object.publish_group(
                home,
                held,
                RECOVERY_ROLE_COUNT,
                |held, _| {
                    // Preflight the complete consent group before any publication.
                    issuer.preflight(held, offer, self.flat.id, self.terms(), accepted)?;
                    Ok::<_, Error>(())
                },
                |held, group, origin, ()| {
                    let prepared = issuer
                        .preflight(held, offer, self.flat.id, self.terms(), accepted)
                        .expect("preflighted consent under the same Turn");
                    let (receipts, object) =
                        prepared.publish_founding(group, |held, _, _| {
                            let delete = retirement.publish_recovery(
                                held,
                                &self.flat,
                                accepted[DELETE_POSITION],
                            );
                            let flat = Flat {
                                id: self.flat.id,
                                slot: self.flat.slot,
                                pages: self.flat.pages,
                                granule: self.flat.granule,
                            };
                            RecoverableObject { flat, delete }
                        });
                    let storage = held
                        .access(&self.content)
                        .expect("original content storage");
                    let ConstructionState::Private { storage, .. } =
                        core::mem::replace(storage, ConstructionState::Published(issue))
                    else {
                        unreachable!("preflighted private content storage")
                    };
                    let content = ContentIndex::new(self.flat.id, storage)
                        .expect("private preflighted content storage");
                    let state = held.access(&flat_slot.state).expect("original Flat slot");
                    flat_slot.install(
                        state,
                        self.flat.id,
                        Contract::Recoverable(RecoveryContract {
                            origin,
                            issue,
                            content,
                            retirement,
                            span: None,
                        }),
                    );
                    (object, receipts)
                },
                FoundingSeal(()),
            )?;
            Ok(receipts)
        })?
    }

    fn replay(
        &self,
        held: &mut TurnAccess<'_>,
        issuer: &RecoveryIssuer,
        offer: RecoveryOffer,
        accepted: &[RecoveryConsent; RECOVERY_ROLE_COUNT],
        retirement: &FlatRetirement,
    ) -> Result<Option<[ReceiveId; RECOVERY_ROLE_COUNT]>, Error> {
        let state = held.access(&self.content).expect("protected constructor");
        let original = match state {
            ConstructionState::Private {
                offer: original, ..
            } if original.map(|o| o.id()) == Some(offer.id()) => return Ok(None),
            ConstructionState::Private { .. } => return Err(Error::Scope),
            ConstructionState::Published(original) => original,
        };
        if *original != offer.id() || !retirement.receives_delete(&accepted[DELETE_POSITION]) {
            return Err(Error::Scope);
        }
        Ok(Some(issuer.replay(held, offer, accepted)?))
    }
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
        self.check_holding_scope(expected)?;
        let instance = self.instance.as_mut().ok_or(Error::Gone)?;
        let Contract::Recoverable(contract) = &mut instance.contract else {
            return Err(Error::Scope);
        };
        let holding = self.holdings.original_mut(expected)?;
        Ok((
            &mut contract.content,
            holding.content.as_mut().ok_or(Error::Scope)?,
        ))
    }

    pub(in crate::basis::flat) fn recovery_return(&self) -> Result<&'static FlatRetirement, Error> {
        Ok(self.recovery_contract()?.retirement)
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
        let content = holding.content.as_ref().ok_or(Error::Scope)?;
        if permit.flat != self.id || !permit.extent.covers(holding.range) {
            return Err(Error::Scope);
        }
        match (state.phase(), permit.role, content.disposition()) {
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

#[cfg(test)]
#[path = "../../../../tests/basis/flat/recoverable.rs"]
mod tests;
