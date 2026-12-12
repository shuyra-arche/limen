//! Admit delayed RAM only on the installed layout. The image supplies the
//! original range evidence, storage and access. Server spends the allowance.
use super::{
    Retirement,
    metadata::{Group, Groups, PendStorage, Storage},
};
use crate::{
    basis::{
        cage::Segment,
        pend::{Error, PendPool},
        unit::UnitPermit,
    },
    units::request::Grant,
    utils::{
        allocator::treaty::{
            self as allocator, Allowance, LookupObservation, RegionDescription, pool::Pool,
        },
        sync::treaty::TurnMode::Fast,
    },
};
use core::mem::MaybeUninit;
use metal::{
    memory::{
        access::treaty::ram::MappedRange,
        mmu::internal::{PAGE_BYTES, layout::Plan},
    },
    model::{Alignment, PhysicalRange},
};

pub struct Region {
    description: RegionDescription,
    evidence: Retirement,
    original: Option<allocator::Grant>,
}
impl Region {
    pub fn new(description: RegionDescription, evidence: Retirement) -> Self {
        Self {
            description,
            evidence,
            original: None,
        }
    }
}

pub struct Direct {
    pub allowance: &'static Allowance,
    pub delayed: &'static mut [Region],
    pub routes: [PhysicalRange; 2],
    pub units: [PhysicalRange; 2],
    pub extension: Option<PhysicalRange>,
    pub storage: &'static mut DirectStorage,
    pub mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    pub observations: &'static mut [LookupObservation],
}

pub struct DirectStorage {
    routes: PendStorage<Grant>,
    units: PendStorage<UnitPermit>,
    extension: Storage<Segment>,
    route_owner: MaybeUninit<Groups<Grant>>,
    unit_owner: MaybeUninit<Groups<UnitPermit>>,
    cage_owner: MaybeUninit<Group<Segment>>,
}
impl DirectStorage {
    pub const fn new() -> Self {
        Self {
            routes: PendStorage::new(),
            units: PendStorage::new(),
            extension: Storage::new(),
            route_owner: MaybeUninit::uninit(),
            unit_owner: MaybeUninit::uninit(),
            cage_owner: MaybeUninit::uninit(),
        }
    }
}
pub(super) struct Pools {
    pub extension: Option<&'static Pool<'static, Segment>>,
    pub routes: &'static PendPool<Grant>,
    pub units: &'static PendPool<UnitPermit>,
}

impl Direct {
    fn check(&self, plan: &Plan<'_>) -> Result<(), Error> {
        let source = self.allowance.source();
        let bad = allocator::Error::Range;
        for (i, region) in self.delayed.iter().enumerate() {
            let range = region.description.physical;
            if plan.direct_range(range).is_none()
                || !region
                    .evidence
                    .completed()
                    .is_some_and(|proof| proof.covers(range))
            {
                return Err(bad.into());
            }
            if self.delayed[..i]
                .iter()
                .any(|r| r.description.physical.overlaps(range))
                || source.regions().any(|(_, r)| r.physical.overlaps(range))
            {
                return Err(allocator::Error::Overlap.into());
            }
        }
        let ranges = self
            .routes
            .into_iter()
            .chain(self.units)
            .chain(self.extension);
        let mut bytes = 0u64;
        for (i, range) in ranges.clone().enumerate() {
            if !range.start().get().is_multiple_of(PAGE_BYTES)
                || !range.length().get().is_multiple_of(PAGE_BYTES)
                || plan.direct_range(range).is_none()
                || !(self
                    .delayed
                    .iter()
                    .any(|r| r.description.physical.covers(range))
                    || source.regions().any(|(_, r)| r.physical.covers(range)))
            {
                return Err(bad.into());
            }
            if ranges.clone().take(i).any(|other| other.overlaps(range)) {
                return Err(allocator::Error::Overlap.into());
            }
            bytes = bytes.checked_add(range.length().get()).ok_or(bad)?;
        }
        if bytes > self.allowance.balance()?.available().get() {
            return Err(allocator::Error::Balance.into());
        }
        Ok(())
    }

    /// # Safety
    /// The original installed Usage backs the whole Direct interval. Each
    /// delayed Region is independently retired. No other issuer, processor
    /// or device may use the supplied pages throughout founding.
    #[inline(never)]
    pub(super) unsafe fn install(self, plan: &Plan<'_>) -> Result<Pools, Error> {
        self.check(plan)?;
        for region in self.delayed {
            let grant = unsafe {
                region
                    .evidence
                    .grant(self.allowance.source(), region.description)
            }?;
            let original = region.original.insert(grant);
            let _id = original.admit(Fast)?;
            native_fixture!(@observe { assert_eq!(original.admit(Fast), Ok(_id)); });
        }
        let _before = self.allowance.balance()?.occupied().get();
        let align = Alignment::new(PAGE_BYTES).ok_or(allocator::Error::Layout)?;
        let storage = self.storage;
        let [records, edges] = self.routes;
        let routes = storage
            .route_owner
            .write(storage.routes.prepare(records, edges, align)?);
        let [records, edges] = self.units;
        let units = storage
            .unit_owner
            .write(storage.units.prepare(records, edges, align)?);
        let extension = if let Some(range) = self.extension {
            let owner = storage
                .cage_owner
                .write(storage.extension.prepare(range, align)?);
            Some(unsafe { owner.install(self.allowance, self.mapped, self.observations) }?)
        } else {
            None
        };
        let routes = unsafe { routes.install(self.allowance, self.mapped, self.observations) }?.0;
        let units = unsafe { units.install(self.allowance, self.mapped, self.observations) }?.0;
        native_fixture!(@observe {
            let bytes:u64 = self.routes.into_iter().chain(self.units).chain(self.extension).map(|r|r.length().get()).sum();
            assert_eq!(self.allowance.balance().unwrap().occupied().get(),_before+bytes);
            metal::boot::treaty::write("PASS delayed Direct admitted once and used for Route and Unit pools\n");
        });
        Ok(Pools {
            routes,
            units,
            extension,
        })
    }
}
