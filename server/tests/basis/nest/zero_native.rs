//! Publish and retire actual logical capacity with no native material input.
#[path = "retirement_owner.rs"]
mod retirement_owner;
use core::{
    fmt::Write,
    mem::{MaybeUninit, size_of},
};
use limen_server::basis::cage::CageStorage;
use limen_server::{
    basis::{nest::*, pend::DirectSlot},
    metal::sync::treaty::TurnMode::Fast,
};
use limen_treaty::model::{NestAddress, NestRange};

pub fn check() {
    macro_rules! sample {
        ($contexts:literal) => {{
            static mut OWNER: MaybeUninit<Nest> = MaybeUninit::uninit();
            static mut SPANS: SpanStorage<0> = SpanStorage::new();
            static mut MAPPINGS: MappingStorage<0> = MappingStorage::new();
            static mut PROJECTIONS: ProjectionStorage<0> = ProjectionStorage::new();
            static mut CONTEXTS: ContextStorage<$contexts> = ContextStorage::new();
            static mut ASSOCIATIONS: AssociationStorage<0> = AssociationStorage::new();
            static MANAGEMENT: DirectSlot<NestManagement> = DirectSlot::new();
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
            let NestPublication {id, management, revoker, object} = owner.publish_empty(home.directory(), domain, &MANAGEMENT, &CLOSE, Fast).unwrap();
            assert_eq!(owner.observe(id).unwrap().phase, Phase::Open);
            if $contexts != 0 {
                static CONTEXT: DirectSlot<ContextPermit> = DirectSlot::new();
                static CONTEXT_CLOSE: ContextClose = ContextClose::new();
                let (context, grant, end) = owner.create_empty_context(management,
                    ContextPublication::new(&CONTEXT, &CONTEXT_CLOSE), Fast).unwrap();
                let observed = owner.inspect_context(grant, Fast).unwrap();
                assert_eq!(observed.phase, Phase::Open);
                assert!(observed.custody.is_none());
                object.seal(Fast).unwrap();
                assert!(matches!(owner.create_empty_context(management, ContextPublication::new(&CONTEXT, &CONTEXT_CLOSE), Fast),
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
                CONTEXT.reclaim(grant.pend_id(), Fast).unwrap();
            }
            if $contexts == 0 { revoker.revoke().unwrap(); }
            management.release().unwrap();
            let (custody, returned) = retirement_owner::detach(&object, &CLOSE);
            custody.shut(Fast).unwrap();
            assert_eq!(owner.advance_retirement(id), Ok(Progress::Retired));
            custody.acknowledge(Fast).unwrap();
            MANAGEMENT.reclaim(management.pend_id(), Fast).unwrap();
            returned.retire(Fast).unwrap();
            assert_eq!(CLOSE.original(), Ok(None));
            assert_eq!(owner.observe(id), Err(Error::Gone));
            let persistent = size_of::<Nest>() + size_of::<ContextStorage<$contexts>>()
                + size_of::<DirectSlot<NestManagement>>() + size_of::<NestClose>() + size_of::<CageStorage>()
                + $contexts * (size_of::<DirectSlot<ContextPermit>>() + size_of::<ContextClose>());
            let mut output = limen_server::metal::platform::boot::treaty::console().unwrap();
            writeln!(output, "zero-native,C={},M=0,P=0,S=0,A=0,sources=0,I=0,effects=0,direct={},close={},persistent={}",
                $contexts, 1+$contexts, 1+$contexts, persistent).unwrap();
        }};
    }
    sample!(0);
    sample!(1);
}
