//! Trusted Recoverable Flat first publication and exact independently held roles.

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{PageCount, PageSize},
};

use super::super::{
    Error, Flat, FlatId, FlatRetirement, FlatStorage, TurnAccess, TurnLock, TurnMode, TurnWorkspace,
};
use super::ContentStorage;
use crate::basis::cage::consent::{IssueId, ReceiveId};
use crate::basis::cage::{Directory, DirectoryAppointment, ObjectSlot};
use crate::utils::identity::treaty::Use;

use super::contract::{
    DELETE_POSITION, RECOVERY_ROLE_COUNT, ROLES, RecoveryConsent, RecoveryIssuer, RecoveryOffer,
    RecoveryPermit, RecoveryRole, Source,
};

pub(in crate::basis) struct FoundingSeal(());

/// Recoverable custody can be dismantled after return. Ordinary
/// publication would bypass the original group and its DELETE recipient.
pub type RecoverableObject = super::super::FlatObject<super::super::FlatDelete, RecoveryPermit>;

/// Prepaid private metadata for one exact upcoming generation. It remains
/// here on any failed group admission. An ordinary constructor may win the
/// still-unpublished slot, in which case this offer can never name later
/// generations automatically.
pub struct RecoverableConstruction<const CAPACITY: usize> {
    home: DirectoryAppointment,
    object: &'static ObjectSlot<RecoverableObject>,
    flat: Flat,
    allow_discard: bool,
    content: TurnLock<Construction<CAPACITY>>,
}

// The private table moves once. A published constructor can only
// replay its original issue, even if the issuer has since been reused.
type Construction<const N: usize> =
    Use<(&'static mut ContentStorage<N>, Option<RecoveryOffer>), IssueId>;

impl FlatStorage {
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
        if PageRange::new(PageOffset::new(0), PageOffset::new(pages.get())).is_none() {
            return Err((Error::Capacity, storage));
        };
        let generation = self.state.acquire(|state| state.next_identity(self));
        let id = match generation {
            Ok(Ok(id)) => id,
            Ok(Err(error)) => return Err((error, storage)),
            Err(error) => return Err((error.into(), storage)),
        };
        Ok(RecoverableConstruction {
            home: home.appoint(),
            object,
            flat: Flat { id, pages, granule },
            allow_discard,
            content: TurnLock::new(Use::Pending((storage, None))),
        })
    }
}

impl<const CAPACITY: usize> RecoverableConstruction<CAPACITY> {
    /// Withdraw the private material. Previously returned offers and consents stay
    /// in their owners' positions, but cannot publish this or another construction.
    /// After commit the constructor retains only its original delivery history.
    pub fn into_storage(mut self) -> Result<&'static mut ContentStorage<CAPACITY>, Self> {
        if matches!(self.content.get_mut(), Use::Ready(_)) {
            return Err(self);
        }
        let Use::Pending((storage, _)) = self.content.into_inner() else {
            unreachable!("private constructor")
        };
        Ok(storage)
    }

    pub fn id(&self) -> FlatId {
        self.flat.id
    }

    fn terms(&self) -> [RecoveryPermit; RECOVERY_ROLE_COUNT] {
        let extent = self.flat.recovery_extent();
        ROLES.map(|role| {
            let role = match role {
                RecoveryRole::ContentAuthority { .. } => RecoveryRole::ContentAuthority {
                    discard: self.allow_discard,
                },
                role => role,
            };
            RecoveryPermit {
                flat: self.flat.id,
                extent,
                role,
            }
        })
    }

    pub fn offer(&self, issuer: &RecoveryIssuer) -> Result<RecoveryOffer, Error> {
        let previous = self.content.acquire(|position| match position {
            Use::Pending((_, offer)) => Ok(*offer),
            Use::Ready(_) => Err(Error::Conflict),
        })??;
        let mut work = TurnWorkspace::<3>::new();
        let mut plan = work.plan();
        plan.insert(&self.content).expect("private construction");
        issuer.plan_offer(&mut plan)?;
        if let Some(original) = previous {
            original.plan_record(&mut plan)?;
        }
        plan.acquire(TurnMode::Fast, |held| {
            let Use::Pending((_, current)) =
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
            let Use::Pending((_, current)) =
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
        plan.insert(&self.flat.id.storage().state)
            .expect("original Flat slot");
        plan.insert(&self.content)
            .expect("prepared content storage");
        let home = self.home.directory();
        self.object.plan_publication(home, &mut plan);
        retirement.plan_publication(&mut plan);
        issuer.plan(offer, &accepted, &mut plan)?;
        plan.acquire(mode, |held| {
            if let Some(receipts) = self.replay(held, issuer, offer, &accepted, retirement)? {
                return Ok(receipts);
            }
            let flat_slot = self.flat.id.storage();
            let state = held.access(&flat_slot.state).expect("original Flat slot");
            if state.next_identity(flat_slot)? != self.flat.id {
                return Err(Error::Gone);
            }
            retirement.preflight_recovery(held, &accepted[DELETE_POSITION])?;
            let (_, receipts) = self.object.publish_group(
                home,
                held,
                RECOVERY_ROLE_COUNT,
                |held, _| {
                    issuer
                        .preflight(held, offer, self.flat.id, self.terms(), accepted)
                        .map_err(Error::from)
                },
                |held, group, origin, prepared| {
                    let (receipts, object) =
                        prepared.publish_founding(held, group, |held, issue, _| {
                            assert_eq!(issue, offer.id());
                            let storage = held
                                .access(&self.content)
                                .expect("original content storage");
                            let Use::Pending((storage, _)) =
                                core::mem::replace(storage, Use::Ready(issue))
                            else {
                                unreachable!("preflighted private storage")
                            };
                            let decisions = storage
                                .table(self.flat.id)
                                .expect("private preflighted content storage");
                            let source = Source {
                                span: None,
                                origin,
                                issue,
                                decisions,
                            };
                            let flat = self.flat.rebind();
                            let delete = flat.install(held, retirement, Some(source));
                            RecoverableObject::new(flat, delete)
                        });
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
        match held.access(&self.content).expect("protected constructor") {
            Use::Pending((_, Some(original))) if original.id() == offer.id() => return Ok(None),
            Use::Ready(issue) if *issue == offer.id() => {}
            _ => return Err(Error::Scope),
        }
        if !retirement.receives_delete(&accepted[DELETE_POSITION]) {
            return Err(Error::Scope);
        }
        Ok(Some(issuer.replay(held, offer, accepted)?))
    }
}

#[cfg(test)]
#[path = "../../../../tests/basis/flat/recoverable.rs"]
mod tests;
