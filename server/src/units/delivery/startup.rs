//! One funded mailbox between the first User and a distinct peer Cage.
//! The owner supplies the queue, the role storage and both endpoint budgets.
//! Only the original Server establishes the grants and chooses each audience.
use super::{Domain, Messages, Provider, Roles};
use crate::{
    basis::{
        cage::CageOwner,
        copy::{Permit, Rights},
        pend::{
            HOLDING_AUTHORITY_TURNS, HOLDING_PINS, HoldingAccess, PendPool,
            role::{Class, Issuer, Limit, RolePermit},
        },
        room::{Occupancy, Room},
    },
    cross::continuation::UnitPool,
    units::request::{DispatchError, RouteAccess, Routes},
    utils::sync::treaty::{TurnLock, TurnMode::Fast, TurnWorkspace},
};
use core::mem::MaybeUninit;
use metal::processor::treaty::DispatchSet;

/// An external audience uses this provider to open its own Route. For a
/// paired User the dispatcher has already taken responsibility for that Route.
/// The words are meaningful only in the supplied peer Cage.
pub struct Peer<const N: usize, const R: usize, const H: usize> {
    pub provider: &'static Provider<N, R, H>,
    pub domain: Domain,
    pub handles: [u64; 2],
}

/// The server publishes the three non-distributable roles into the two
/// original Cages. The first Cage receives either [Receive, Branch] for
/// Cage or [Pull, Deliver] for Copy. Only a PULL-only source is shared.
pub struct Startup<const N: usize, const R: usize, const H: usize, P = &'static CageOwner> {
    pub first: Domain,
    /// An independently owned Cage, or () when the Loader supplies it.
    pub peer: P,
    pub result: &'static TurnLock<Option<Peer<N, R, H>>>,
    pub home: &'static CageOwner,
    pub records: &'static PendPool<RolePermit>,
    /// Owner-retained Receive, Branch, Deliver issuers, in that order.
    pub issuers: [&'static Issuer; 3],
    pub messages: Messages<N>,
    pub pull: HoldingAccess<Permit>,
    pub storage: &'static mut MaybeUninit<Provider<N, R, H>>,
}

// Only the capacities of an actual delivery provider vary between positions.
pub(in crate::units) trait Install {
    fn install(
        &'static mut self,
        units: &'static UnitPool,
        user: &CageOwner,
        peer: &CageOwner,
        handles: &mut [u64],
    ) -> (Domain, &'static dyn Mailbox, [u64; 2]);
}
pub(in crate::units) trait Mailbox: Sync {
    fn routes(&self, domain: Domain) -> &Routes;
    fn service(
        &self,
        domain: Domain,
        route: Option<&RouteAccess>,
        room: &Room,
        set: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError>;
}

impl<const N: usize, const R: usize, const H: usize> Mailbox for Provider<N, R, H> {
    fn routes(&self, domain: Domain) -> &Routes {
        self.routes(domain)
    }
    fn service(
        &self,
        domain: Domain,
        route: Option<&RouteAccess>,
        room: &Room,
        set: &DispatchSet<Occupancy>,
    ) -> Result<bool, DispatchError> {
        // Even a peer which no longer has a live Route can leave an
        // outstanding history. Advance each independent directory once.
        match route {
            Some(route) => self.service_call(domain, route, room, set),
            None => Ok(self.advance_history(domain).unwrap_or(false)),
        }
    }
}

impl<const N: usize, const R: usize, const H: usize, P> Install for Startup<N, R, H, P> {
    fn install(
        &'static mut self,
        units: &'static UnitPool,
        user: &CageOwner,
        peer: &CageOwner,
        handles: &mut [u64],
    ) -> (Domain, &'static dyn Mailbox, [u64; 2]) {
        assert_eq!(handles.len(), 2);
        assert!(R != 0 && H != 0 && self.messages.identity != [0, 0]);
        assert!(self.result.acquire(|slot| slot.is_none()).unwrap());
        assert!(self.records.free_records().unwrap() >= 3);
        let (receiver, sender) = match self.first {
            Domain::Cage => (user, peer),
            Domain::Copy => (peer, user),
        };
        let queue = self.messages.queue;
        {
            let mut work = TurnWorkspace::<{ HOLDING_AUTHORITY_TURNS + 1 }>::new();
            let mut pins = [const { None }; HOLDING_PINS];
            let mut plan = work.plan_with_pins(&mut pins);
            queue.plan(&mut plan);
            self.pull.plan_authority(&mut plan).unwrap();
            plan.acquire(Fast, |held| {
                let permit = self.pull.resolve(held).unwrap();
                permit.check(self.messages.id, Rights::PULL).unwrap();
                assert!(permit.only_pull());
                queue.check_distribution(held, self.pull).unwrap();
            })
            .unwrap();
        }
        let issue = |issuer: &'static Issuer, class, holder: &CageOwner| {
            let limit = Limit::new(class, 0).unwrap();
            let receipt = holder.reserve_initial(1).unwrap();
            let (role, _) = issuer
                .publish(
                    self.home.directory(),
                    self.records,
                    holder,
                    receipt,
                    limit,
                    Fast,
                )
                .unwrap();
            let local = holder.receipts().initial_result(receipt).unwrap().unwrap();
            let word = holder.expose_handle(local.as_slice()[0]).unwrap().word();
            holder.receipts().forget(receipt).unwrap();
            (role, word)
        };
        let [r, b, d] = self.issuers;
        let (receive, r) = issue(r, Class::RECEIVE, receiver);
        let (branch, b) = issue(b, Class::BRANCH, receiver);
        let (deliver, d) = issue(d, Class::DELIVER, sender);
        let receipt = sender.reserve().unwrap();
        let local = queue
            .share_permit_to_cage(self.pull, sender, receipt, Fast)
            .unwrap();
        sender.receipts().forget(receipt).unwrap();
        let p = sender.expose_handle(local).unwrap().word();
        let provider = &*self.storage.write(
            Provider::new(
                units,
                receiver,
                Roles {
                    receive,
                    branch,
                    deliver,
                },
                None,
                Some(self.messages),
                None,
            )
            .unwrap(),
        );
        let (initial, domain, other) = match self.first {
            Domain::Cage => ([r, b], Domain::Copy, [p, d]),
            Domain::Copy => ([p, d], Domain::Cage, [r, b]),
        };
        handles.copy_from_slice(&initial);
        self.result
            .acquire(|slot| {
                assert!(slot.is_none());
                *slot = Some(Peer {
                    provider,
                    domain,
                    handles: other,
                });
            })
            .unwrap();
        (self.first, provider, other)
    }
}
