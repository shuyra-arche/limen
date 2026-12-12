//! A real role, Tick and original edge supply on the bare virt test machine.
use core::mem::MaybeUninit;
use limen_server::{
    basis::{
        cage::{
            CageOwner, CageStorage, CloseProgress, LocalHandle, ObjectProgress, ObjectSlot,
            Published,
        },
        pend::{
            HoldingSlot, Pend, PendId, PendPool, RecordCursor, RecordDiscovery, RootSupply,
            role::{Issuer, Limit, RolePermit},
        },
        sign::{SignPermit, SignRights, Tick, TickGrants, TickOwner, TickPublication},
    },
    cross::holding::CageSource,
    entry::boot::Boot,
    units::communication::interrupt::{BindingId, InterruptSource, ProgrammingId, Progress},
    utils::{
        allocator::treaty::pool::{GroupSlot, Pool, Stable},
        sync::treaty::TurnMode::Slow,
    },
};
use metal::{interrupt::treaty::RouteControl, model::PhysicalAddress};

#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../../basis/pend/material.rs"]
mod pend_material;
#[path = "../../basis/sign/material.rs"]
mod sign_material;

type Source = InterruptSource<1>;
static CAGE: CageStorage = CageStorage::new();
static TICK_SLOT: ObjectSlot<TickOwner<1>> = ObjectSlot::new();
static HOLD: HoldingSlot<SignPermit> = HoldingSlot::new();
static mut INDEX: TickGrants<1> = TickGrants::new();
static mut TICK: MaybeUninit<Tick<1>> = MaybeUninit::uninit();
static mut ROLES: MaybeUninit<PendPool<RolePermit>> = MaybeUninit::uninit();
static mut RECORDS: MaybeUninit<Pool<'static, Stable<Pend<RolePermit>>>> = MaybeUninit::uninit();
static mut GROUP: [GroupSlot<'static, Stable<Pend<RolePermit>>>; 1] = [GroupSlot::EMPTY];
static mut ISSUER: MaybeUninit<Issuer> = MaybeUninit::uninit();
static mut IRQ: MaybeUninit<Source> = MaybeUninit::uninit();

pub(super) struct Fixture {
    pub irq: &'static Source,
    pub binding: BindingId,
    cage: CageOwner,
    control: LocalHandle,
    root: PendId,
    tick: &'static Tick<1>,
    grant: TickPublication<1>,
    original: pend_material::Return,
}

impl Fixture {
    /// One-shot, before secondary processors, DMA or address translation.
    #[inline(never)]
    pub(super) unsafe fn new(boot: &Boot<'_>, controller: PhysicalAddress, number: u32) -> Self {
        let (roles, original, issuer, tick) = unsafe {
            let edges = pend_material::prepare(boot, memory::extent(0x8440_0000, 0x8440_2000));
            sign_material::prepare(boot, memory::extent(0x8440_2000, 0x8440_4000), edges);
            let (pool, original) = pend_material::install(
                boot,
                memory::extent(0x8440_4000, 0x8440_6000),
                &mut *(&raw mut GROUP),
            );
            let records = (&mut *(&raw mut RECORDS)).write(pool);
            let roles = (&mut *(&raw mut ROLES)).write(PendPool::new(records, edges));
            let issuer = (&mut *(&raw mut ISSUER))
                .write(Issuer::new(Limit::new(Source::class(), 0).unwrap()));
            let tick = Tick::with_grants(&mut *(&raw mut TICK), &mut *(&raw mut INDEX));
            (roles, original, issuer, tick)
        };
        let cage = CAGE.create().unwrap();
        let first = cage.reserve_initial(1).unwrap();
        let (target, root) = issuer
            .publish(
                cage.directory(),
                roles,
                &cage,
                first,
                Limit::new(Source::class(), 0).unwrap(),
                Slow,
            )
            .unwrap();
        let control = cage
            .receipts()
            .initial_result(first)
            .unwrap()
            .unwrap()
            .as_slice()[0];
        cage.receipts().forget(first).unwrap();
        let grant = tick
            .create_tick(
                cage.directory(),
                &TICK_SLOT,
                SignRights::ALL,
                RootSupply::new(sign_material::supply(), &HOLD),
                Slow,
            )
            .unwrap();
        let tick = tick.source();
        let irq = unsafe { (&mut *(&raw mut IRQ)).write(Source::new(controller, number, target)) };
        let binding = irq
            .bind(
                (CageSource::from_owner(&cage), control),
                tick,
                grant.holding,
                Slow,
            )
            .unwrap();
        Self {
            irq,
            binding,
            cage,
            control,
            root: root.pend_id(),
            tick,
            grant,
            original,
        }
    }

    pub(super) fn program(&self, round: u64) -> ProgrammingId {
        self.irq
            .rearm(
                (CageSource::from_owner(&self.cage), self.control),
                self.binding,
                round,
                Slow,
            )
            .unwrap()
    }

    pub(super) fn consume(&self) {
        assert!(
            self.tick
                .lower_with_permit(self.grant.holding, Slow)
                .unwrap()
        );
        assert!(
            !self
                .tick
                .lower_with_permit(self.grant.holding, Slow)
                .unwrap()
        );
    }

    /// All controller contexts and the RTC have drained their original work.
    pub(super) unsafe fn retire(
        &self,
        program: ProgrammingId,
        route: &mut impl RouteControl<Retired = ()>,
    ) {
        self.irq
            .unbind(
                (CageSource::from_owner(&self.cage), self.control),
                self.binding,
                Slow,
            )
            .unwrap();
        assert!(self.irq.finalize(self.binding, Slow).is_err());
        unsafe { self.irq.isolate(self.binding, route) }.unwrap();
        self.irq.finalize(self.binding, Slow).unwrap();
        assert_eq!(
            self.irq.inspect_programming(program),
            Ok(Progress::Completed)
        );
        self.irq.forget_retired(self.binding).unwrap();
        let control = (CageSource::from_owner(&self.cage), self.control);
        let next = self
            .irq
            .bind(control, self.tick, self.grant.holding, Slow)
            .unwrap();
        assert_ne!(self.binding, next);
        assert!(self.irq.notify(self.binding, Slow).is_err());
        self.irq.unbind(control, next, Slow).unwrap();
        self.irq.retire_unprogrammed(next, Slow).unwrap();
    }

    #[inline(never)]
    pub(super) fn finish(self) {
        let (issuer, roles) = unsafe {
            (
                (&*(&raw const ISSUER)).assume_init_ref(),
                (&*(&raw const ROLES)).assume_init_ref(),
            )
        };
        CageSource::from_owner(&self.cage)
            .release(self.control, Slow)
            .unwrap();
        self.grant.holding.release().unwrap();
        self.tick.collect_grants(self.grant.id, 2).unwrap();
        let control = self.irq.control();
        control.revoke(Slow).unwrap();
        assert!((0..128).any(|_| control.advance(Slow).unwrap() == ObjectProgress::Detached));
        let returned = issuer.returned().unwrap().unwrap();
        returned.take().unwrap();
        reclaim(control, roles, self.root);
        returned.retire(Slow).unwrap();
        let tick = &self.grant.object;
        tick.revoke(Slow).unwrap();
        assert!((0..128).any(|_| tick.advance(Slow).unwrap() == ObjectProgress::Detached));
        let returned = TICK_SLOT.returned().unwrap().unwrap();
        returned.take().unwrap().retire().unwrap();
        reclaim(tick, sign_material::supply(), self.grant.revoker.pend_id());
        returned.retire(Slow).unwrap();
        self.cage.begin_close().unwrap();
        assert!((0..64).any(|_| self.cage.advance_close(Slow).unwrap() == CloseProgress::Retired));
        pend_material::refund(
            unsafe { (&*(&raw const RECORDS)).assume_init_ref() },
            self.original,
        );
        sign_material::finish();
        pend_material::finish();
    }
}
fn reclaim<T: Send, P: Copy + Send + Sync>(
    object: &Published<T>,
    pool: &'static PendPool<P>,
    original: PendId,
) {
    let mut cursor = RecordCursor::default();
    for _ in 0..64 {
        match object.discover_root(pool, &mut cursor, 64).unwrap() {
            RecordDiscovery::Found(record) if record.pend_id() == original => {
                return record.reclaim(Slow).unwrap();
            }
            RecordDiscovery::Found(_) | RecordDiscovery::More => {}
            RecordDiscovery::End => break,
        }
    }
    panic!("missing original grant")
}
