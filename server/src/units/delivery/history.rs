//! The two domains own separate prepaid directories. Each entry locates
//! its own result directly. No Route or live receive lookup is needed.
use super::{Domain, Role};
use crate::{
    basis::{
        cage::LocalReceive,
        pend::{RegisteredUse, Registration, UseTarget, WeakGrant, role::RolePermit},
        unit::ExecutionBindingId,
    },
    units::request::{Rejection, reject_pend},
    utils::{
        identity::treaty::{LocalPosition, Outcome, Use},
        sync::treaty::{TurnAccess, TurnLock, TurnMode, TurnWorkspace},
    },
};
use limen_treaty::units::delivery::RequestKey;

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Original {
    pub key: u64,
    pub request: RequestKey,
    pub binding: ExecutionBindingId,
    pub receive: LocalReceive,
}
struct Record {
    original: Original,
    grant: WeakGrant<RolePermit>,
    registration: RegisteredUse,
}
type Entry = LocalPosition<Outcome<(), ()>, Option<Record>>;
pub(super) struct State<const H: usize> {
    entries: [Entry; H],
    cursor: usize,
}
pub(super) struct Directory<const H: usize>(pub(super) TurnLock<State<H>>);

impl<const H: usize> Directory<H> {
    pub const fn new() -> Self {
        Self(TurnLock::new(State {
            entries: [const {
                LocalPosition {
                    generation: None,
                    audience: None,
                    state: Outcome::Vacant,
                }
            }; H],
            cursor: 0,
        }))
    }

    fn find(
        &self,
        held: &mut TurnAccess<'_>,
        authority: Role,
        key: u64,
        request: RequestKey,
    ) -> Result<(usize, Registration), Rejection> {
        held.access(&self.0)
            .unwrap()
            .entries
            .iter()
            .enumerate()
            .find_map(|(slot, e)| {
                let r = e.audience.as_ref()?;
                (r.original.key == key
                    && r.original.request == request
                    && r.grant.id() == authority.pend_id()
                    && matches!(e.state.use_result(), Some(Use::Ready(()))))
                .then(|| (slot, r.registration.locator()))
            })
            .ok_or(Rejection::Stale)
    }
    pub fn inspect(
        &self,
        held: &mut TurnAccess<'_>,
        authority: Role,
        key: u64,
        request: RequestKey,
        forget: bool,
    ) -> Result<(), Rejection> {
        let (slot, registration) = self.find(held, authority, key, request)?;
        if forget {
            self.remove(held, slot, registration).map_err(reject_pend)?;
        }
        Ok(())
    }

    /// Only synchronous operations are admitted. The successful decision and
    /// edge become visible with the effect. Failure drops an unpublished use.
    pub fn publish<T>(
        &self,
        held: &mut TurnAccess<'_>,
        authority: Role,
        original: Original,
        effect: impl FnOnce(&mut TurnAccess<'_>) -> Result<T, Rejection>,
    ) -> Result<T, Rejection> {
        let entries = &held.access(&self.0).unwrap().entries;
        if entries.iter().filter_map(|e| e.audience.as_ref()).any(|r| {
            r.original.receive == original.receive || r.original.request == original.request
        }) {
            return Err(Rejection::Stale);
        }
        let (slot, generation) = entries
            .iter()
            .enumerate()
            .find_map(|(slot, e)| {
                if e.audience.is_some() {
                    return None;
                }
                Some((slot, e.next_generation()?))
            })
            .ok_or(Rejection::Capacity)?;
        let target = UseTarget::new::<Domain>(
            // The authenticated Route owns a globally unique namespace.
            // Moving the provider cannot change an existing use identity.
            0,
            core::num::NonZeroU64::new(original.request.route[1]).ok_or(Rejection::Stale)?,
            slot,
            generation,
        );
        let prepared = authority.prepare_use(held, target).map_err(reject_pend)?;
        let result = effect(held)?;
        let registration = prepared.publish(held);
        let entry = &mut held.access(&self.0).unwrap().entries[slot];
        entry.audience = Some(Record {
            original,
            grant: WeakGrant::new(authority),
            registration,
        });
        entry.advance(generation, Outcome::Ready(()));
        Ok(result)
    }
    fn remove(
        &self,
        held: &mut TurnAccess<'_>,
        slot: usize,
        registration: Registration,
    ) -> Result<(), crate::basis::pend::Error> {
        registration.unregister(held)?;
        let entry = &mut held.access(&self.0).unwrap().entries[slot];
        assert!(entry.state.forget(|_| None));
        entry.audience = None;
        Ok(())
    }
    /// The sole delivery root cannot derive. Sharing and transferring it
    /// preserve the same grant. No observer can outlive this locked sample.
    pub fn advance(&self) -> Result<bool, crate::basis::pend::Error> {
        let candidate = self.0.acquire(|s| {
            if H == 0 {
                return None;
            }
            let slot = s.cursor;
            s.cursor = (slot + 1) % H;
            let entry = &s.entries[slot];
            let r = entry.audience.as_ref()?;
            Some((
                slot,
                entry.generation,
                r.original,
                r.grant,
                r.registration.locator(),
            ))
        })?;
        let Some((slot, generation, original, grant, registration)) = candidate else {
            return Ok(false);
        };
        if grant.retains()? {
            return Ok(false);
        }
        let mut work = TurnWorkspace::<3>::new();
        let mut pins = [None];
        let mut plan = work.plan_with_pins(&mut pins);
        plan.include(&self.0);
        registration.plan_retirement(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| {
            let e = &held.access(&self.0).unwrap().entries[slot];
            if e.generation != generation
                || !e.audience.as_ref().is_some_and(|r| {
                    r.original == original && r.registration.locator() == registration
                })
            {
                return Ok(false);
            }
            self.remove(held, slot, registration)?;
            Ok(true)
        })?
    }
}
