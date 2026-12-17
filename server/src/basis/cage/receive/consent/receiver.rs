//! The original consent and local holding under the recipient's Turn.
use super::{IssueId, Offer, Outcome, Receive, ReceiveId, State, Terms, Use, reserve};
use crate::basis::pend::Observe;
use crate::basis::pend::{
    Error, HoldingAccess, HoldingIdentity, HoldingOwner, HoldingPosition, PendLocator, Position,
    PositionSeal, PreparedPosition, PreparedUse, Sweep, UseTarget,
};
use crate::utils::{
    identity::treaty::Generation,
    sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
};
use core::{any::TypeId, marker::PhantomData, ptr};

#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Reservation<Source, Permit> {
    issue: IssueId,
    index: usize,
    terms: Terms<Source, Permit>,
}

pub struct Published<S> {
    issue: IssueId,
    index: usize,
    source: S,
    root: PendLocator,
}
type ReceiverState<S, P> = State<Reservation<S, P>, Published<S>, HoldingPosition>;
pub type Target<S, P> = Receive<Reservation<S, P>, Published<S>, HoldingPosition>;

impl<Source: Send + 'static, Permit: Copy + Send + Sync + 'static> HoldingOwner
    for Target<Source, Permit>
{
    fn plan(&'static self, plan: &mut TurnPlan<'_, '_>) {
        plan.include(&self.0);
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

    fn resolve_position<'a>(
        &'static self,
        held: &'a mut TurnAccess<'_>,
        epoch: Option<Generation>,
        index: usize,
        _seal: PositionSeal,
    ) -> Result<&'a mut HoldingPosition, Error> {
        if epoch.is_some() || index != 0 {
            return Err(Error::Receiver);
        }
        self.protected(held)?
            .audience
            .as_mut()
            .ok_or(Error::Receiver)
    }
}

impl<Source: Send + 'static, Permit: Copy + Send + Sync + 'static> Target<Source, Permit> {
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

    /// Project acting access only from the actual installed contribution
    /// after checking this receiver generation and its original publication.
    fn project(
        &'static self,
        state: &ReceiverState<Source, Permit>,
        root: PendLocator,
    ) -> Result<HoldingAccess<Permit>, Error> {
        let installation = state.audience.as_ref().ok_or(Error::Receiver)?;
        let holding = installation.holding().ok_or(Error::Exhausted)?;
        if holding.locator() != root {
            return Err(Error::Receiver);
        }
        let generation = installation.generation().ok_or(Error::Receiver)?;
        holding
            .access(self, Position::single(generation))
            .ok_or(Error::Receiver)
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
            match state.state {
                Outcome::Ready(Published { root, .. }) => Some(root),
                _ => None,
            }
        })?;
        if let Some(root) = root {
            root.plan_received(plan)?;
        }
        Ok(())
    }

    pub fn claim(&'static self) -> Result<Receiver<Source, Permit>, Error> {
        self.appoint(HoldingPosition::EMPTY)?;
        Ok(Receiver {
            owner: self,
            local: (),
        })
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
    ) -> Result<Receiver<Source, Permit, Handle>, Error>
    where
        Permit: Copy,
    {
        if !self.matches_consent(&consent) {
            return Err(Error::Receiver);
        }
        let state = self.protected(held)?;
        consent.check(state)?;
        match state.state {
            Outcome::Ready(Published { issue, .. })
                if issue == consent.issue
                    && !state.audience.as_ref().ok_or(Error::Receiver)?.is_vacant() =>
            {
                Ok(Receiver {
                    owner: self,
                    local: Handle(consent.id.generation, PhantomData),
                })
            }
            _ => Err(Error::Receiver),
        }
    }
}

/// Unique actual recipient; it can consent or read only in its own receiver.
pub struct Receiver<Source: 'static, Permit: 'static, Local = ()> {
    owner: &'static Target<Source, Permit>,
    local: Local,
}

/// Non-authorizing exact target consent. Only the participant's Receiver
/// or the domain's joint publication can settle it.
#[derive(Clone, Copy)]
pub struct Consent<Source: 'static, Permit: 'static> {
    position: &'static Target<Source, Permit>,
    id: ReceiveId,
    issue: IssueId,
    index: usize,
}

impl<Source, Permit> Consent<Source, Permit> {
    pub fn id(&self) -> ReceiveId {
        self.id
    }

    fn check(&self, state: &ReceiverState<Source, Permit>) -> Result<(), Error> {
        if state.generation != Some(self.id.generation) || matches!(state.state, Outcome::Vacant) {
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
        plan.insert(&self.owner.0).expect("original receiver Turn");
        plan.acquire(mode, |held| {
            offer.check_consent(held, index, source, permit)?;
            let position = self.owner.protected(held).expect("original receiver Turn");
            let original = Reservation {
                issue: offer.id(),
                index,
                terms: Terms { source, permit },
            };
            let generation = match position.state {
                Outcome::Vacant => reserve(position, original)?,
                Outcome::Pending(existing) if existing == original => {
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
            position: self.owner,
            id: ReceiveId {
                slot: ptr::from_ref(self.owner).addr(),
                generation,
            },
            issue,
            index,
        }
    }

    /// Recover the legitimate recipient's original consent or delivered
    /// identity after the immediate caller has lost the returned value.
    pub fn resume(&self) -> Result<Option<Consent<Source, Permit>>, Error> {
        Ok(self.owner.acquire(|state| {
            let (issue, index) = match state.state {
                Outcome::Pending(original) => (original.issue, original.index),
                Outcome::Ready(Published { issue, index, .. }) => (issue, index),
                Outcome::Vacant => return None,
                Outcome::Closing(never) => match never {},
            };
            let generation = state.generation.expect("original receive generation");
            Some(self.consent_at(generation, issue, index))
        })?)
    }

    /// Target withdrawal is ordered against the same jointly published
    /// offer. It cannot withdraw an already published holding.
    pub fn withdraw(&self, consent: Consent<Source, Permit>) -> Result<(), Error> {
        if !ptr::eq(consent.position, self.owner) {
            return Err(Error::Receiver);
        }
        self.owner.acquire(|state| {
            consent.check(state)?;
            match state.state {
                Outcome::Pending(reserved)
                    if reserved.issue == consent.issue && reserved.index == consent.index =>
                {
                    state.state = Outcome::Vacant;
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
    ) -> Result<Option<(Receiver<Source, Permit, Handle>, Revoker<Source, Permit>)>, Error> {
        self.owner.acquire(|state| {
            self.check(id, state)?;
            match state.state.use_result() {
                Some(Use::Ready(Published { .. })) => {
                    if state.audience.as_ref().ok_or(Error::Receiver)?.is_vacant() {
                        return Ok(None);
                    }
                    let holding = Receiver {
                        owner: self.owner,
                        local: Handle(id.generation, PhantomData),
                    };
                    Ok(Some((holding, Revoker(holding))))
                }
                _ => Err(Error::Receiver),
            }
        })?
    }

    /// Resolve an acting local generation only within this receiver.
    pub fn lookup(&self, handle: Handle) -> Result<Receiver<Source, Permit, Handle>, Error> {
        let id = ReceiveId {
            slot: ptr::from_ref(self.owner).addr(),
            generation: handle.0,
        };
        self.read(id)?
            .map(|(access, _)| access)
            .ok_or(Error::Exhausted)
    }

    /// Forget the exact delivered receipt after its installed holding and
    /// domain relationships have settled. The typed Pool owns physical return.
    pub fn acknowledge(&self, id: ReceiveId) -> Result<(), Error> {
        let root = self.owner.acquire(|state| {
            self.check(id, state)?;
            match state.state {
                Outcome::Ready(Published { root, .. }) => Ok(root),
                _ => Err(Error::Receiver),
            }
        })??;
        let mut work = TurnWorkspace::<4>::new();
        let mut pins = [const { None }; 1];
        let mut plan = work.plan_with_pins(&mut pins);
        // A detached or returned root cannot be republished at its old
        // identity. Its receipt can still be acknowledged after reclamation.
        self.owner.plan(&mut plan);
        let already_settled = match root.plan_root_retirement(&mut plan) {
            Ok(()) => false,
            Err(Error::Receiver) => true,
            Err(error) => return Err(error),
        };
        plan.acquire(TurnMode::Fast, |held| {
            let state = self.owner.protected(held)?;
            self.check(id, state)?;
            if !matches!(state.state, Outcome::Ready(Published{ root: original, .. }) if original == root)
            {
                return Err(Error::Receiver);
            }
            let vacant = state.audience.as_ref().ok_or(Error::Receiver)?.is_vacant();
            // Preserve the receipt contract: unsettled domain relationships
            // take precedence over a still installed receiving holding.
            if !already_settled {
                root.check_relationships(held)?;
            }
            if !vacant {
                return Err(Error::Receiver);
            }
            if !already_settled {
                root.detach_empty_root(held)?;
            }
            assert!(self.owner.protected(held)?.state.forget(|_|None));
            Ok(())
        })?
    }

    fn check(&self, id: ReceiveId, state: &ReceiverState<Source, Permit>) -> Result<(), Error> {
        if id.slot != ptr::from_ref(self.owner).addr()
            || state.generation != Some(id.generation)
            || matches!(state.state, Outcome::Vacant)
        {
            return Err(Error::Receiver);
        }
        Ok(())
    }
}

/// A singleton's local handle is just its generation. The receiver
/// supplies the namespace. Issue and source are read at the owner.
pub struct Handle<Role = ()>(Generation, PhantomData<fn() -> Role>);
impl<R> Copy for Handle<R> {}
impl<R> Clone for Handle<R> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, P, R> Copy for Receiver<S, P, Handle<R>> {}
impl<S, P, R> Clone for Receiver<S, P, Handle<R>> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<S, P> PartialEq for Receiver<S, P, Handle<Observe>> {
    fn eq(&self, other: &Self) -> bool {
        ptr::eq(self.owner, other.owner) && self.local.0 == other.local.0
    }
}
impl<S, P> Eq for Receiver<S, P, Handle<Observe>> {}
impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync>
    Receiver<Source, Permit, Handle<Observe>>
{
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
}

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Receiver<Source, Permit, Handle> {
    pub fn reference(&self) -> Receiver<Source, Permit, Handle<Observe>> {
        Receiver {
            owner: self.owner,
            local: Handle(self.local.0, PhantomData),
        }
    }

    /// The actual consuming domain must use its own retained founding
    /// IssueId. A distinct issuer over the same value grants no access.
    pub fn resolve(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        self.live(held, issue, source)
    }
}

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync, Role>
    Receiver<Source, Permit, Handle<Role>>
{
    pub fn id(&self) -> ReceiveId {
        ReceiveId {
            slot: ptr::from_ref(self.owner).addr(),
            generation: self.local.0,
        }
    }
    pub fn handle(&self) -> Handle<Role> {
        self.local
    }
    fn live(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<Permit, Error> {
        self.installation(held, issue, source)?.resolve(held)
    }

    /// Identify the original installation without projecting authority to
    /// the observer. Liveness still has to be checked for each new effect.
    pub(in crate::basis) fn holding_identity(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<HoldingIdentity, Error> {
        Ok(self.installation(held, issue, source)?.identity())
    }

    fn installation(
        &self,
        held: &mut TurnAccess<'_>,
        issue: IssueId,
        source: Source,
    ) -> Result<HoldingAccess<Permit>, Error> {
        let state = self.owner.protected(held)?;
        let (issued_by, original_source, root) = self.original(state)?;
        if issued_by != issue || original_source != source {
            return Err(Error::Receiver);
        }
        self.owner.project(state, root)
    }

    pub fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.owner.plan_receipt(self.id(), plan)
    }

    fn original(
        &self,
        state: &ReceiverState<Source, Permit>,
    ) -> Result<(IssueId, Source, PendLocator), Error> {
        if state.generation != Some(self.local.0) {
            return Err(Error::Receiver);
        }
        match state.state {
            Outcome::Ready(Published {
                issue,
                source,
                root,
                ..
            }) => Ok((issue, source, root)),
            _ => Err(Error::Receiver),
        }
    }
}

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Receiver<Source, Permit, Handle> {
    pub(in crate::basis) fn prepare_use(
        &self,
        held: &mut TurnAccess<'_>,
        target: UseTarget,
    ) -> Result<PreparedUse, Error> {
        let state = self.owner.protected(held)?;
        let (_, _, root) = self.original(state)?;
        self.owner.project(state, root)?.prepare_use(held, target)
    }

    pub(super) fn access(&self) -> Result<HoldingAccess<Permit>, Error> {
        self.owner.acquire(|state| {
            let (_, _, root) = self.original(state)?;
            self.owner.project(state, root)
        })?
    }

    /// Consumes the original external holding even after independent revoke.
    pub fn release(self) -> Result<(), Error> {
        self.access()?.release()
    }

    /// Include the original receiver and all participants of its last-root
    /// settlement, including the actual Pool for a supplied root.
    pub(crate) fn plan_retirement(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        self.owner.plan(plan);
        // A completed concurrent retirement may already have consumed this
        // receipt. Its domain's joint record is rechecked at commitment.
        let root = self
            .owner
            .acquire(|state| self.original(state).ok().map(|(_, _, root)| root))?;
        if let Some(root) = root {
            root.plan_root_retirement(plan)?;
        }
        Ok(())
    }

    /// A domain can jointly record the last use of an installed role,
    /// consume its holding, and acknowledge its exact local receipt.
    pub(crate) fn release_and_acknowledge_locked(
        self,
        held: &mut TurnAccess<'_>,
    ) -> Result<(), Error> {
        let state = self.owner.protected(held)?;
        let (_, _, root) = self.original(state)?;
        self.owner
            .project(state, root)?
            .release_pooled_root_locked(held)?;
        assert!(self.owner.protected(held)?.state.forget(|_| None));
        Ok(())
    }
}

/// Revocation affects only its own original sibling root and generation.
pub struct Revoker<Source: 'static, Permit: 'static>(Receiver<Source, Permit, Handle>);

impl<Source: Copy + Eq + Send, Permit: Copy + Send + Sync> Revoker<Source, Permit> {
    pub fn revoke(&self) -> Result<(), Error> {
        self.begin_revoke().map(|_| ())
    }

    /// Return the exact sweep so registered resource owners can accept their exits.
    pub fn begin_revoke(&self) -> Result<Sweep, Error> {
        let (_, _, root) = self.0.owner.acquire(|state| self.0.original(state))??;
        root.revoke_received(super::ReceiveSeal(()))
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
        if !matches!(position.state, Outcome::Pending(reserved)
        if reserved == Reservation {
            issue: self.issue,
            index: self.index,
            terms: Terms { source, permit },
        }) {
            return Err(Error::Receiver);
        }
        position
            .audience
            .as_ref()
            .ok_or(Error::Receiver)?
            .next_generation()?;
        Ok(())
    }

    pub(super) fn prepare_holding(
        &self,
        held: &mut TurnAccess<'_>,
    ) -> Result<PreparedPosition, Error> {
        PreparedPosition::vacant(self.position, held)
    }

    pub(super) fn record_publication(
        self,
        held: &mut TurnAccess<'_>,
        source: Source,
        root: HoldingAccess<Permit>,
    ) {
        let state = self.position.protected(held).expect("joint receiver Turn");
        state.state.resolve(Published {
            issue: self.issue,
            index: self.index,
            source,
            root: root.installed(),
        });
    }
}

#[cfg(test)]
impl<Source: Send + 'static, Permit: Copy + Send + Sync + 'static> Target<Source, Permit> {
    pub(super) fn is_vacant_for_test(&self) -> Result<bool, Error> {
        self.acquire(|state| matches!(state.state, Outcome::Vacant))
    }

    pub(super) fn exhaust_generation_for_test(&self) -> Result<(), Error> {
        self.acquire(|state| state.generation = Some(Generation::LAST))
    }
}

#[cfg(test)]
impl<Source: Send + 'static, Permit: Copy + Send + Sync + 'static> Receiver<Source, Permit> {
    pub(super) fn holding_generation_for_test(&self) -> Result<Option<Generation>, Error> {
        self.owner.acquire(|state| {
            state
                .audience
                .as_ref()
                .and_then(HoldingPosition::generation)
        })
    }
}
