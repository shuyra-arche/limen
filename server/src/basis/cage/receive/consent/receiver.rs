//! The original consent and local holding under the recipient's Turn.
use super::{IssueId, Offer, ReceiveId, Terms};
use crate::basis::pend::{
    Error, HeldPend, HoldingOwner, HoldingPosition, PositionRef, PositionSeal, PreparedPosition,
    PreparedUse, RootReceipt, Sweep, UseTarget,
};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnPlan, TurnWorkspace},
};
use core::{any::TypeId, ptr};

#[derive(Clone, Copy, Eq, PartialEq)]
struct Reservation<Source, Permit> {
    issue: IssueId,
    index: usize,
    terms: Terms<Source, Permit>,
}

enum ReceiveRecord<Source, Permit: 'static> {
    Vacant,
    Consenting(Reservation<Source, Permit>),
    Published {
        issue: IssueId,
        index: usize,
        source: Source,
        root: RootReceipt<Permit>,
    },
}

struct ReceiverState<Source, Permit: 'static> {
    owned: bool,
    generation: Option<Generation>,
    record: ReceiveRecord<Source, Permit>,
    position: HoldingPosition,
}

/// The actual recipient's prepaid stable receive and holding position.
/// Different positions produce independently revocable sibling roots.
pub struct ConsentSlot<Source: 'static, Permit: 'static>(TurnLock<ReceiverState<Source, Permit>>);

impl<Source: Send + 'static, Permit: Copy + Send + Sync> HoldingOwner
    for ConsentSlot<Source, Permit>
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        let _ = plan.insert(&self.0);
    }

    fn accepts_permit(&self, permit: TypeId) -> bool {
        permit == TypeId::of::<Permit>()
    }

    fn check_distribution(
        &'static self,
        _held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
    ) -> Result<(), Error> {
        if epoch.is_some() {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn inspect<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a HoldingPosition, Error> {
        if epoch.is_some() || index != 0 {
            return Err(Error::Receiver);
        }
        Ok(&self.protected(held)?.position)
    }

    fn withdraw(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        _seal: PositionSeal,
    ) -> Result<HeldPend, Error> {
        if epoch.is_some() || index != 0 {
            return Err(Error::Receiver);
        }
        self.protected(held)?.position.withdraw(generation)
    }

    fn accept(
        &'static self,
        held: &mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        generation: Generation,
        holding: HeldPend,
        _seal: PositionSeal,
    ) {
        assert!(epoch.is_none() && index == 0);
        assert!(holding.has_permit::<Permit>());
        self.protected(held)
            .expect("joint receiver Turn")
            .position
            .accept(generation, holding);
    }
}

impl<Source: Send + 'static, Permit: Copy + Send + Sync> ConsentSlot<Source, Permit> {
    fn protected<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
    ) -> Result<&'a mut ReceiverState<Source, Permit>, Error> {
        held.access(&self.0).ok_or(Error::Protection)
    }

    fn acquire<R>(
        &self,
        f: impl FnOnce(&mut ReceiverState<Source, Permit>) -> R,
    ) -> Result<R, Error> {
        Ok(self.0.acquire(f)?)
    }

    fn plan_receipt(
        &'static self,
        id: ReceiveId,
        plan: &mut TurnPlan<'_, '_>,
    ) -> Result<(), Error> {
        plan.insert(&self.0).map_err(|_| Error::Protection)?;
        let root = self.acquire(|state| {
            if state.generation != Some(id.generation) {
                return None;
            }
            match state.record {
                ReceiveRecord::Published { root, .. } => Some(root),
                _ => None,
            }
        })?;
        if let Some(root) = root {
            root.holding().plan(plan)?;
        }
        Ok(())
    }

    pub const fn new() -> Self {
        Self(TurnLock::new(ReceiverState {
            owned: false,
            generation: None,
            record: ReceiveRecord::Vacant,
            position: HoldingPosition::EMPTY,
        }))
    }

    pub fn claim(&'static self) -> Result<Receiver<Source, Permit>, Error> {
        self.acquire(|state| {
            if state.owned {
                return Err(Error::Installed);
            }
            state.owned = true;
            Ok(Receiver(self))
        })?
    }

    /// Check the actual resident owner's appointed position independently
    /// of the issuer's otherwise valid group consent.
    pub(crate) fn matches_consent(&self, consent: &Consent<Source, Permit>) -> bool {
        ptr::eq(self, consent.position)
    }

    /// A domain's own embedded recipient may retain its genuine published
    /// holding with its resource record in the original publication Turn.
    pub(crate) fn installed(
        &'static self,
        held: &mut TurnAccess<'_>,
        consent: Consent<Source, Permit>,
    ) -> Result<Holding<Source, Permit>, Error>
    where
        Permit: Copy,
    {
        if !self.matches_consent(&consent) {
            return Err(Error::Receiver);
        }
        let state = self.protected(held)?;
        consent.check(state)?;
        match state.record {
            ReceiveRecord::Published { issue, .. }
                if issue == consent.issue && !state.position.is_vacant() =>
            {
                Ok(Holding {
                    position: self,
                    id: consent.id,
                    issued_by: issue,
                })
            }
            _ => Err(Error::Receiver),
        }
    }
}

impl<Source: Send + 'static, Permit: Copy + Send + Sync> Default for ConsentSlot<Source, Permit> {
    fn default() -> Self {
        Self::new()
    }
}

/// Unique actual recipient; it can consent or read only in its own receiver.
pub struct Receiver<Source: 'static, Permit: 'static>(&'static ConsentSlot<Source, Permit>);

/// Non-authorizing exact target consent. Only the participant's Receiver
/// or the domain's joint publication can settle it.
#[derive(Clone, Copy)]
pub struct Consent<Source: 'static, Permit: 'static> {
    position: &'static ConsentSlot<Source, Permit>,
    id: ReceiveId,
    issue: IssueId,
    index: usize,
}

impl<Source, Permit> Consent<Source, Permit> {
    pub fn id(&self) -> ReceiveId {
        self.id
    }

    fn check(&self, state: &ReceiverState<Source, Permit>) -> Result<(), Error> {
        if state.generation != Some(self.id.generation)
            || matches!(state.record, ReceiveRecord::Vacant)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

impl<Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync> Receiver<Source, Permit> {
    /// Explicitly consent to the original issue, role, source and permission
    /// as a real owner separate from the issuer. Replaying exact consent
    /// before publication returns the original slot generation.
    pub fn consent<const N: usize>(
        &self,
        offer: Offer<Source, Permit, N>,
        index: usize,
        source: Source,
        permit: Permit,
        mode: TurnMode,
    ) -> Result<Consent<Source, Permit>, Error> {
        let mut workspace = TurnWorkspace::<2>::new();
        let mut plan = workspace.plan();
        offer.plan_record(&mut plan).expect("original offer Turn");
        plan.insert(&self.0.0).expect("original receiver Turn");
        plan.acquire(mode, |held| {
            offer.check_consent(held, index, source, permit)?;
            let position = self.0.protected(held).expect("original receiver Turn");
            let original = Reservation {
                issue: offer.id(),
                index,
                terms: Terms { source, permit },
            };
            let generation = match position.record {
                ReceiveRecord::Vacant => {
                    let generation =
                        Generation::next(position.generation).ok_or(Error::IdentityExhausted)?;
                    position.generation = Some(generation);
                    position.record = ReceiveRecord::Consenting(original);
                    generation
                }
                ReceiveRecord::Consenting(existing) if existing == original => {
                    position.generation.expect("original consent generation")
                }
                _ => return Err(Error::Installed),
            };
            Ok(self.consent_at(generation, original.issue, original.index))
        })?
    }

    fn consent_at(
        &self,
        generation: Generation,
        issue: IssueId,
        index: usize,
    ) -> Consent<Source, Permit> {
        Consent {
            position: self.0,
            id: ReceiveId {
                slot: ptr::from_ref(self.0).addr(),
                generation,
            },
            issue,
            index,
        }
    }

    /// Recover the legitimate recipient's original consent or delivered
    /// identity after the immediate caller has lost the returned value.
    pub fn resume(&self) -> Result<Option<Consent<Source, Permit>>, Error> {
        Ok(self.0.acquire(|state| {
            let (issue, index) = match state.record {
                ReceiveRecord::Consenting(original) => (original.issue, original.index),
                ReceiveRecord::Published { issue, index, .. } => (issue, index),
                ReceiveRecord::Vacant => return None,
            };
            let generation = state.generation.expect("original receive generation");
            Some(self.consent_at(generation, issue, index))
        })?)
    }

    /// Target withdrawal is ordered against the same jointly published
    /// offer. It cannot withdraw an already published holding.
    pub fn withdraw(&self, consent: Consent<Source, Permit>) -> Result<(), Error> {
        if !ptr::eq(consent.position, self.0) {
            return Err(Error::Receiver);
        }
        self.0.acquire(|state| {
            consent.check(state)?;
            match state.record {
                ReceiveRecord::Consenting(reserved)
                    if reserved.issue == consent.issue && reserved.index == consent.index =>
                {
                    state.record = ReceiveRecord::Vacant;
                    Ok(())
                }
                _ => Err(Error::Receiver),
            }
        })?
    }

    /// Read only the genuine installed holding and its independent revoker.
    /// A released holder remains released even when its receipt is replayed.
    pub fn read(
        &self,
        id: ReceiveId,
    ) -> Result<Option<(Holding<Source, Permit>, Revoker<Source, Permit>)>, Error> {
        self.0.acquire(|state| {
            self.check(id, state)?;
            match state.record {
                ReceiveRecord::Published { issue, .. } => {
                    if state.position.is_vacant() {
                        return Ok(None);
                    }
                    let holding = Holding {
                        position: self.0,
                        id,
                        issued_by: issue,
                    };
                    Ok(Some((holding, Revoker(holding))))
                }
                _ => Err(Error::Receiver),
            }
        })?
    }

    /// Forget the exact delivered receipt after its installed holding and
    /// domain relationships have settled. The typed Pool owns physical return.
    pub fn acknowledge(&self, id: ReceiveId) -> Result<(), Error> {
        let root = self.0.acquire(|state| {
            self.check(id, state)?;
            match state.record {
                ReceiveRecord::Published { root, .. } => Ok(root),
                _ => Err(Error::Receiver),
            }
        })??;
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        // A detached or returned root cannot be republished at its old
        // identity. Its receipt can still be acknowledged after reclamation.
        let already_settled = match root.plan_retirement(&mut plan) {
            Ok(()) => false,
            Err(Error::Receiver) => true,
            Err(error) => return Err(error),
        };
        plan.acquire(TurnMode::Fast, |held| {
            let state = self.0.protected(held)?;
            self.check(id, state)?;
            if !matches!(state.record, ReceiveRecord::Published { root: original, .. } if original == root)
            {
                return Err(Error::Receiver);
            }
            let vacant = state.position.is_vacant();
            // Preserve the receipt contract: unsettled domain relationships
            // take precedence over a still installed receiving holding.
            if !already_settled {
                root.check_relationships(held)?;
            }
            if !vacant {
                return Err(Error::Receiver);
            }
            if !already_settled {
                root.detach_empty(held)?;
            }
            self.0.protected(held)?.record = ReceiveRecord::Vacant;
            Ok(())
        })?
    }

    fn check(&self, id: ReceiveId, state: &ReceiverState<Source, Permit>) -> Result<(), Error> {
        if id.slot != ptr::from_ref(self.0).addr()
            || state.generation != Some(id.generation)
            || matches!(state.record, ReceiveRecord::Vacant)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Holding<Source: 'static, Permit: 'static> {
    position: &'static ConsentSlot<Source, Permit>,
    id: ReceiveId,
    issued_by: IssueId,
}

/// Observation of an exact installed receive position. A reference may
/// be passed to a prospective counterparty without handing it permission
/// to act, revoke or consume the recipient's actual holding.
#[derive(Clone, Copy)]
pub struct Reference<Source: 'static, Permit: 'static> {
    position: &'static ConsentSlot<Source, Permit>,
    id: ReceiveId,
    issued_by: IssueId,
}

impl<Source, Permit> Reference<Source, Permit> {
    pub(in crate::basis) fn identity(self) -> (ReceiveId, IssueId) {
        (self.id, self.issued_by)
    }
}

impl<Source, Permit> PartialEq for Reference<Source, Permit> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.position, other.position)
            && self.id == other.id
            && self.issued_by == other.issued_by
    }
}

impl<Source, Permit> Eq for Reference<Source, Permit> {}

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Reference<Source, Permit> {
    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.position.plan_receipt(self.id, plan)
    }

    /// Verify liveness against the actual retained source and founding
    /// issue. This observation never returns an acting permit.
    pub fn validate(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<(), Error> {
        self.live(held, issue, source).map(|_| ())
    }

    /// Observe that the current holder also has the exact expected terms.
    pub fn validate_permit(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
        expected: Permit,
    ) -> Result<(), Error>
    where
        Permit: Eq,
    {
        if self.live(held, issue, source)? != expected {
            return Err(Error::Receiver);
        }
        Ok(())
    }

    fn live(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        let state = self.position.protected(held)?;
        if state.generation != Some(self.id.generation) || issue != self.issued_by {
            return Err(Error::Receiver);
        }
        match state.record {
            ReceiveRecord::Published {
                issue: original,
                source: original_source,
                root,
                ..
            } if original == issue && original_source == source => root.holding().resolve(held),
            _ => Err(Error::Receiver),
        }
    }
}

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Holding<Source, Permit> {
    pub fn id(&self) -> ReceiveId {
        self.id
    }

    pub fn reference(&self) -> Reference<Source, Permit> {
        Reference {
            position: self.position,
            id: self.id,
            issued_by: self.issued_by,
        }
    }

    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.position.plan_receipt(self.id, plan)
    }

    /// The actual consuming domain must use its own retained founding
    /// IssueId. A distinct issuer over the same value grants no access.
    pub fn resolve(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        let state = self.position.protected(held)?;
        let (original_source, root) = self.original(state)?;
        if self.issued_by != issue || original_source != source {
            return Err(Error::Receiver);
        }
        root.holding().resolve(held)
    }

    fn original(
        &self,
        state: &ReceiverState<Source, Permit>,
    ) -> Result<(Source, RootReceipt<Permit>), Error> {
        if state.generation != Some(self.id.generation) {
            return Err(Error::Receiver);
        }
        match state.record {
            ReceiveRecord::Published {
                issue,
                source,
                root,
                ..
            } if issue == self.issued_by => Ok((source, root)),
            _ => Err(Error::Receiver),
        }
    }

    pub(in crate::basis) fn prepare_use(
        &self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, Error> {
        let (_, root) = self.original(self.position.protected(held)?)?;
        root.holding().prepare_use(held, target)
    }

    /// Consumes the original external holding even after independent revoke.
    pub fn release(self) -> Result<(), Error> {
        let (_, root) = self.position.acquire(|state| self.original(state))??;
        root.holding().release()
    }

    /// Include the original receiver and all participants of its last-root
    /// settlement, including the actual Pool for a supplied root.
    pub(crate) fn plan_retirement(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.position.plan(plan);
        // A completed concurrent retirement may already have consumed this
        // receipt. Its domain's joint record is rechecked at commitment.
        let root = self
            .position
            .acquire(|state| self.original(state).ok().map(|(_, root)| root))?;
        if let Some(root) = root {
            root.plan_retirement(plan)?;
        }
        Ok(())
    }

    /// A domain can jointly record the last use of an installed role,
    /// consume its holding, and acknowledge its exact local receipt.
    pub(crate) fn release_and_acknowledge_locked(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let state = self.position.protected(held)?;
        let (_, root) = self.original(state)?;
        root.release_last(held)?;
        self.position.protected(held)?.record = ReceiveRecord::Vacant;
        Ok(())
    }
}

/// Revocation affects only its own original sibling root and generation.
pub struct Revoker<Source: 'static, Permit: 'static>(Holding<Source, Permit>);

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Revoker<Source, Permit> {
    pub fn revoke(&self) -> Result<(), Error> {
        self.begin_revoke().map(|_| ())
    }

    /// Return the exact sweep so registered resource owners can accept their exits.
    pub fn begin_revoke(&self) -> Result<Sweep, Error> {
        let (_, root) = self.0.position.acquire(|state| self.0.original(state))??;
        root.revoker().revoke()
    }
}

impl<Source, Permit> Consent<Source, Permit> {
    pub(super) fn matches_role(&self, issue: IssueId, index: usize) -> bool {
        self.issue == issue && self.index == index
    }

    pub(super) fn same_position(&self, other: &Self) -> bool {
        ptr::eq(self.position, other.position)
    }

    pub(super) fn plan_position(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.position.0).map_err(|_| Error::Protection)
    }
}

impl<Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync> Consent<Source, Permit> {
    pub(super) fn check_publication(
        &self,
        held: &mut TurnAccess<'_>,
        source: Source,
        permit: Permit,
    ) -> Result<(), Error> {
        let position = self.position.protected(held)?;
        self.check(position)?;
        if !matches!(position.record, ReceiveRecord::Consenting(reserved)
        if reserved == Reservation {
            issue: self.issue,
            index: self.index,
            terms: Terms { source, permit },
        }) {
            return Err(Error::Receiver);
        }
        position.position.next_generation()?;
        Ok(())
    }

    pub(super) fn prepare_holding(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        PositionRef::new(self.position, None, 0).prepare(held)
    }

    pub(super) fn record_publication(
        self,
        held: &mut TurnAccess<'_>,
        source: Source,
        root: RootReceipt<Permit>,
    ) {
        let state = self.position.protected(held).expect("joint receiver Turn");
        state.record = ReceiveRecord::Published {
            issue: self.issue,
            index: self.index,
            source,
            root,
        };
    }
}

#[cfg(test)]
impl<Source: Send + 'static, Permit: Copy + Send + Sync> ConsentSlot<Source, Permit> {
    pub(super) fn is_vacant_for_test(&self) -> Result<bool, Error> {
        self.acquire(|state| matches!(state.record, ReceiveRecord::Vacant))
    }

    pub(super) fn exhaust_generation_for_test(&self) -> Result<(), Error> {
        self.acquire(|state| state.generation = Some(Generation::LAST))
    }
}

#[cfg(test)]
impl<Source: Send + 'static, Permit: Copy + Send + Sync> Receiver<Source, Permit> {
    pub(super) fn holding_generation_for_test(&self) -> Result<Option<Generation>, Error> {
        self.0.acquire(|state| state.position.generation())
    }
}

#[cfg(test)]
impl<Source: Copy + Eq + Send, Permit: Copy + Eq + Send + Sync> Holding<Source, Permit> {
    pub(super) fn root_for_test(&self) -> Result<RootReceipt<Permit>, Error> {
        self.position
            .acquire(|state| self.original(state).map(|(_, root)| root))?
    }
}
