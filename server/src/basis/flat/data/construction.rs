//! Trusted Recoverable Flat first publication and exact independently held roles.

use {
    limen_treaty::model::{PageOffset, PageRange},
    metal::model::{PageCount, PageSize},
};

use super::super::{
    Contract, Error, Flat, FlatId, FlatRetirement, FlatStorage, TurnAccess, TurnLock, TurnMode,
    TurnWorkspace,
};
use super::{ContentStorage, index::ContentIndex};
use crate::basis::cage::consent::{IssueId, ReceiveId};
use crate::basis::cage::{Directory, DirectoryAppointment, ObjectSlot};

use super::contract::{
    DELETE_POSITION, RECOVERY_ROLE_COUNT, ROLES, RecoveryConsent, RecoveryContract, RecoveryIssuer,
    RecoveryOffer, RecoveryPermit, RecoveryRole,
};

pub(in crate::basis) struct FoundingSeal(());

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
                    let (receipts, object) = prepared.publish_founding(group, |held, _, _| {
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

#[cfg(test)]
#[path = "../../../../tests/basis/flat/recoverable.rs"]
mod tests;
