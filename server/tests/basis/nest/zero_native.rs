//! Publish and retire actual logical capacity with no native material input.
#[path = "retirement_owner.rs"]
mod retirement_owner;
use core::{
    fmt::Write,
    mem::{MaybeUninit, size_of},
};
use limen_server::basis::cage::CageStorage;
use limen_server::{
    basis::{
        nest::*,
        pend::{HoldingSlot, RootSupply},
    },
    entry::boot::Boot,
    metal::{
        memory::allocator::treaty::{Allowance, Config},
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{ByteLength, NestAddress, NestRange};

#[path = "../../entry/boot/material/memory.rs"]
mod memory;
#[path = "../pend/supply.rs"]
mod pend_supply;
#[cfg(target_os = "uefi")]
#[path = "../../entry/boot/material/window.rs"]
mod window;

const PAGE: u64 = 4096;
#[cfg(target_os = "uefi")]
static WINDOW: window::Window<10> = window::Window::new();
static mut BUDGET: Option<Allowance> = None;
static mut MANAGEMENT_SUPPLY: pend_supply::Storage<NestManagement> = pend_supply::Storage::new();
static mut CONTEXT_SUPPLY: pend_supply::Storage<ContextPermit> = pend_supply::Storage::new();

#[cfg(target_os = "uefi")]
pub fn prepare() -> Result<(), uefi::Status> {
    WINDOW.prepare()
}

pub fn check(boot: &Boot<'_>) {
    #[cfg(target_arch = "riscv64")]
    let physical = memory::extent(0x8420_0000, 0x8420_0000 + 10 * PAGE);
    #[cfg(target_arch = "riscv64")]
    let evidence = memory::retirement(boot, physical);
    #[cfg(target_os = "uefi")]
    let (physical, evidence) = {
        use limen_server::entry::boot::{Condition, Retirement};
        let physical = WINDOW.inspect(boot);
        let mut evidence = Retirement::new(physical);
        // This single-hart measurement exclusively retains the checked,
        // conventional window and its original identity mapping.
        unsafe {
            evidence.record(Condition::NoEarlyBorrow);
            evidence.record(Condition::TranslationRetired);
            evidence.record(Condition::DevicesIsolated);
        }
        (physical, evidence)
    };
    let mut scratch = [None; 1];
    let mut regions = boot
        .regions(ByteLength::new(PAGE), Some(&evidence), &mut scratch)
        .unwrap();
    assert!(regions.entries().map(|entry| entry.physical).eq([physical]));
    let start = physical.start().get();
    let backing = memory::extent(start, start + 6 * PAGE);
    let budget = unsafe { &mut *(&raw mut BUDGET) };
    unsafe {
        regions.allocator(
            &mut Some(memory::mapped(backing)),
            Config {
                granule: ByteLength::new(PAGE),
                maximum: ByteLength::new(10 * PAGE),
                regions: 1,
                grains: 10,
                roots: 4,
                allocations: 4,
                returns: 4,
                allowances: 1,
                edits: 32,
            },
            4 * PAGE,
            budget,
            &mut [],
        )
    }
    .unwrap()
    .unwrap();
    let budget = budget.as_ref().unwrap();
    let before = budget.balance().unwrap();
    let funding = unsafe {
        (&mut *(&raw mut MANAGEMENT_SUPPLY)).fund(
            budget,
            memory::extent(start + 6 * PAGE, start + 8 * PAGE),
            memory::mapped,
        )
    };
    let supply = funding.pend;
    let context_funding = unsafe {
        (&mut *(&raw mut CONTEXT_SUPPLY)).fund(
            budget,
            memory::extent(start + 8 * PAGE, start + 10 * PAGE),
            memory::mapped,
        )
    };
    let context_supply = context_funding.pend;
    macro_rules! sample {
        ($contexts:literal) => {{
            static mut OWNER: MaybeUninit<Nest> = MaybeUninit::uninit();
            static mut SPANS: SpanStorage<0> = SpanStorage::new();
            static mut MAPPINGS: MappingStorage<0> = MappingStorage::new();
            static mut PROJECTIONS: ProjectionStorage<0> = ProjectionStorage::new();
            static mut CONTEXTS: ContextStorage<$contexts> = ContextStorage::new();
            static mut ASSOCIATIONS: AssociationStorage<0> = AssociationStorage::new();
            static MANAGEMENT: HoldingSlot<NestManagement> = HoldingSlot::new();
            static HOME: CageStorage = CageStorage::new();
            static CLOSE: NestClose = NestClose::new();
            let owner = unsafe {
                (&mut *(&raw mut OWNER)).write(Nest::new(
                    &mut *(&raw mut SPANS), &mut *(&raw mut MAPPINGS),
                    &mut *(&raw mut PROJECTIONS), &mut *(&raw mut CONTEXTS),
                    &mut *(&raw mut ASSOCIATIONS),
                ).unwrap())
            };
            let domain = NestRange::new(NestAddress::new(4096), NestAddress::new(8192)).unwrap();
            let home = HOME.create().unwrap();
            let NestPublication {id, management, revoker, object} = owner.publish_empty(home.directory(), domain, RootSupply::new(supply, &MANAGEMENT), &CLOSE, Fast).unwrap();
            assert_eq!(owner.observe(id).unwrap().phase, Phase::Open);
            if $contexts != 0 {
                static CONTEXT: HoldingSlot<ContextPermit> = HoldingSlot::new();
                static CONTEXT_CLOSE: ContextClose = ContextClose::new();
                let (context, grant, end) = owner.create_empty_context(management,
                    ContextPublication::new(RootSupply::new(context_supply, &CONTEXT), &CONTEXT_CLOSE), Fast).unwrap();
                let observed = owner.inspect_context(grant, Fast).unwrap();
                assert_eq!(observed.phase, Phase::Open);
                assert!(observed.custody.is_none());
                object.seal(Fast).unwrap();
                assert!(matches!(owner.create_empty_context(management, ContextPublication::new(RootSupply::new(context_supply, &CONTEXT), &CONTEXT_CLOSE), Fast),
                    Err(Error::Pend(limen_server::basis::pend::Error::DistributionClosed))));
                revoker.revoke().unwrap();
                assert_eq!(owner.inspect_context(grant, Fast).unwrap().phase, Phase::Open);
                object.revoke(Fast).unwrap();
                assert!(matches!(owner.inspect_context(grant, Fast), Err(Error::Pend(limen_server::basis::pend::Error::Revoked))));
                let _ = end;

                grant.release().unwrap();
                CONTEXT_CLOSE.shut(owner, context, Fast).unwrap();
                owner.retire_empty_context(context).unwrap();
                CONTEXT_CLOSE.acknowledge(owner, context, Fast).unwrap();
                assert_eq!(CONTEXT_CLOSE.original(), Ok(None));
                retirement_owner::root(grant.pend_id(), |cursor| object.discover_root(context_supply, cursor, 64))
                    .reclaim(Fast).unwrap();
            }
            if $contexts == 0 { revoker.revoke().unwrap(); }
            management.release().unwrap();
            let (custody, returned) = retirement_owner::detach(&object, &CLOSE);
            custody.shut(Fast).unwrap();
            assert_eq!(owner.advance_retirement(id), Ok(Progress::Retired));
            custody.acknowledge(Fast).unwrap();
            retirement_owner::root(management.pend_id(), |cursor| returned.discover_root(supply, cursor, 64))
                .reclaim(Fast).unwrap();
            returned.retire(Fast).unwrap();
            assert_eq!(CLOSE.original(), Ok(None));
            assert_eq!(owner.observe(id), Err(Error::Gone));
            let persistent = size_of::<Nest>() + size_of::<ContextStorage<$contexts>>()
                + size_of::<SpanStorage<0>>() + size_of::<MappingStorage<0>>()
                + size_of::<ProjectionStorage<0>>() + size_of::<AssociationStorage<0>>()
                + size_of::<HoldingSlot<NestManagement>>() + size_of::<NestClose>() + size_of::<CageStorage>()
                + $contexts * (size_of::<HoldingSlot<ContextPermit>>() + size_of::<ContextClose>());
            let shared_fixture = size_of::<pend_supply::Storage<NestManagement>>()
                + size_of::<pend_supply::Storage<ContextPermit>>()
                + size_of::<Option<Allowance>>();
            let mut output = limen_server::metal::platform::boot::treaty::console().unwrap();
            writeln!(output, "zero-native,C={},M=0,P=0,S=0,A=0,sources=0,I=0,effects=0,direct=0,holding={},close={},persistent={},shared-pool-bytes={}",
                $contexts, 1+$contexts, 1+$contexts, persistent, 4*PAGE).unwrap();
            writeln!(output, "zero-native-shared,C={},fixture-bytes={},allocator-backing-extent-bytes={}",
                $contexts, shared_fixture, 6*PAGE).unwrap();
        }};
    }
    sample!(0);
    sample!(1);
    unsafe {
        context_funding.finish();
        funding.finish();
    }
    assert_eq!(budget.balance(), Ok(before));
}
