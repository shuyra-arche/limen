//! Complete container sizes; embedded fields are not additional allocations.
//!
//! A row is a layout observation, not a claim that all rows coexist. In
//! particular, External Custody includes its one EffectStorage, whereas
//! Internal Custody and DeckSlot borrow separately supplied Effects.
use core::{
    fmt::Write,
    mem::{align_of, size_of},
};
use guest::LocalStorage;
use {
    limen_server::{
        basis::{cage, cell, copy, flat, nest, pend, sign, unit},
        cross::custody::{external, fixed, internal},
        utils::{
            allocator::treaty as allocator,
            sync::treaty::{Supply, TurnAccess, TurnPlan, TurnWorkspace},
        },
    },
    metal::{memory::mmu, processor::treaty::Stack},
};

fn row<T>(output: &mut impl Write, name: &str) {
    writeln!(
        output,
        "layout,{name},{},{}",
        size_of::<T>(),
        align_of::<T>()
    )
    .unwrap();
}

fn authority<A: 'static>(output: &mut impl Write, name: &str) {
    use allocator::pool::{Geometry, Stable};

    fn record<T>(output: &mut impl Write, authority: &str, kind: &str) {
        writeln!(
            output,
            "pend-layout,{authority},{kind},{},{}",
            size_of::<T>(),
            align_of::<T>()
        )
        .unwrap();
    }
    record::<A>(output, name, "Authority");
    record::<pend::Pend<A>>(output, name, "Pend");
    record::<Stable<pend::Pend<A>>>(output, name, "StablePend");
    record::<pend::HoldingSlot<A>>(output, name, "HoldingSlot");
    // Report the actual slot geometry, including metadata and alignment, for
    // the same 4 KiB material. An unsupported value must stay distinguishable
    // from an accepted layout; this does not allocate or install a Pool.
    for (kind, geometry) in [
        ("Pend", Geometry::of::<pend::Pend<A>>(4096)),
        ("StablePend", Geometry::of::<Stable<pend::Pend<A>>>(4096)),
    ] {
        match geometry {
            Ok(geometry) => writeln!(
                output,
                "pend-pool,{name},{kind},{},{},{},{}",
                geometry.slots, geometry.stride, geometry.alignment, geometry.tail
            )
            .unwrap(),
            Err(error) => {
                writeln!(output, "pend-pool,{name},{kind},unsupported,{error:?}").unwrap();
            }
        }
    }
}

pub fn report() {
    let mut output = metal::boot::treaty::console().expect("original target console");
    writeln!(output, "layout,type,bytes,alignment").unwrap();
    macro_rules! rows {
        ($($name:literal => $ty:ty),* $(,)?) => { $(row::<$ty>(&mut output, $name);)* };
    }
    rows! {
        "NestStorage" => nest::NestStorage,
        "DeckStorage<0>" => nest::DeckStorage<0>,
        "DeckStorage<1>" => nest::DeckStorage<1>,
        "DeckStorage<3>" => nest::DeckStorage<3>,
        "MemoStorage<0>" => nest::MemoStorage<0>,
        "MemoStorage<1>" => nest::MemoStorage<1>,
        "MemoStorage<2>" => nest::MemoStorage<2>,
        "ViewStorage<0>" => nest::ViewStorage<0>,
        "ViewStorage<1>" => nest::ViewStorage<1>,
        "ViewStorage<3>" => nest::ViewStorage<3>,
        "SpanStorage<0>" => nest::SpanStorage<0>,
        "SpanStorage<1>" => nest::SpanStorage<1>,
        "LinkStorage<0>" => nest::LinkStorage<0>,
        "LinkStorage<1>" => nest::LinkStorage<1>,
        "LinkStorage<3>" => nest::LinkStorage<3>,
        "MemberStorage<0>" => nest::MemberStorage<0>,
        "MemberStorage<1>" => nest::MemberStorage<1>,
        "MemberStorage<2>" => nest::MemberStorage<2>,
        "[Option<Exclusion>; 1]" => [Option<nest::Exclusion>; 1],
        "[Option<Exclusion>; 2]" => [Option<nest::Exclusion>; 2],
        "RecoveryStorage<1>" => nest::RecoveryStorage<1>,
        "RecoveryRequests<1>" => nest::RecoveryRequests<1>,
        "RecoveryRequests<3>" => nest::RecoveryRequests<3>,
        "Qualification" => nest::Qualification,
        "QualificationId" => nest::QualificationId,
        "LinkId" => nest::LinkId,
        "CustodyPosition" => nest::CustodyPosition,
        "NestClose" => nest::NestClose,
        "DeckClose" => nest::DeckClose,
        "HoldingSlot<NestManagement>" => pend::HoldingSlot<nest::NestManagement>,
        "HoldingSlot<NestReserve>" => pend::HoldingSlot<nest::NestReserve>,
        "HoldingSlot<DeckPermit>" => pend::HoldingSlot<nest::DeckPermit>,
        "MemoRetirement" => nest::MemoRetirement,
        "ViewRetirement" => nest::ViewRetirement,
        "ProtectCompletion" => nest::ProtectCompletion,
        "InternalCustody" => internal::Custody<'static, 'static>,
        "RootCustody" => internal::RootCustody,
        "InternalSource" => internal::Source,
        "DeckSlot" => internal::DeckSlot,
        "InternalEffects<0>" => internal::Effects<0>,
        "InternalEffects<1>" => internal::Effects<1>,
        "InternalEffects<3>" => internal::Effects<3>,
        "PreparedSharedOffer<3;2>" => internal::PreparedSharedOffer<3, 2>,
        "ExternalCustody" => external::Custody,
        "RequesterSlot" => external::RequesterSlot,
        "RequesterPeer" => external::RequesterPeer,
        "FixedCustody" => fixed::Custody<'static, 'static>,
        "LocalContext" => mmu::treaty::LocalContext<'static>,
        "Usage" => mmu::internal::Usage<'static, 'static, cell::table::CellPage>,
        "QualifiedRoot" => mmu::internal::QualifiedRoot<cell::table::CellPage>,
        "Translation" => mmu::internal::Translation<cell::table::CellPage>,
        "InternalPeer" => mmu::internal::Peer,
        "OwnedTable" => mmu::internal::OwnedTable<cell::table::CellPage>,
        "OwnedBranch" => mmu::internal::OwnedBranch<cell::table::CellPage>,
    }
    #[cfg(target_arch = "x86_64")]
    rows! {
        "VtdTable" => mmu::table::TableStore<cell::table::CellPage, metal_x86_64::mmu::vtd::translation::Format>,
        "VtdBranch" => mmu::table::TableBranch<cell::table::CellPage, metal_x86_64::mmu::vtd::translation::Format>,
        "AmdViTable" => mmu::table::TableStore<cell::table::CellPage, metal_x86_64::mmu::amdvi::translation::Format>,
        "AmdViBranch" => mmu::table::TableBranch<cell::table::CellPage, metal_x86_64::mmu::amdvi::translation::Format>,
        "VtdDirectory" => metal_x86_64::mmu::vtd::directory::Table,
        "VtdBinding" => Option<metal_x86_64::mmu::vtd::binding::Binding>,
        "VtdSequence" => metal_x86_64::mmu::vtd::binding::Sequence,
        "AmdViDirectory" => metal_x86_64::mmu::amdvi::directory::Table,
        "AmdViQueue" => metal_x86_64::mmu::amdvi::queue::Queue,
        "AmdViCompletion" => metal_x86_64::mmu::amdvi::queue::Completion,
        "AmdViBinding" => Option<metal_x86_64::mmu::amdvi::binding::Binding>,
        "AmdViAdmissions" => metal_x86_64::mmu::amdvi::binding::Admissions,
    }
    #[cfg(target_arch = "aarch64")]
    rows! {
        "SmmuTable" => mmu::table::TableStore<cell::table::CellPage, metal_aarch64::mmu::smmu::translation::Format>,
        "SmmuBranch" => mmu::table::TableBranch<cell::table::CellPage, metal_aarch64::mmu::smmu::translation::Format>,
        "SmmuEntry" => metal_aarch64::mmu::smmu::directory::Entry,
        "SmmuQueue" => metal_aarch64::mmu::smmu::queue::Ring,
        "SmmuBinding" => Option<metal_aarch64::mmu::smmu::Binding>,
        "SmmuSequence" => metal_aarch64::mmu::smmu::Sequence,
    }
    rows! {
        "CellPage" => cell::table::CellPage,
        "CellStorage" => cell::CellStorage,
        "PrivateCell" => cell::PrivateCell,
        "CellObject" => cell::CellObject,
        "ObjectSlot<CellObject>" => cage::ObjectSlot<cell::CellObject>,
        "CageStorage" => cage::CageStorage,
        "CellPermit" => cell::CellPermit,
        "HoldingSlot<CellPermit>" => pend::HoldingSlot<cell::CellPermit>,
        "HoldingAccess<CellPermit>" => pend::HoldingAccess<cell::CellPermit>,
        "UseRequest" => cell::UseRequest,
        "UseStorage<0>" => cell::UseStorage<0>,
        "UseStorage<1>" => cell::UseStorage<1>,
        "UseStorage<2>" => cell::UseStorage<2>,
        "UseStorage<3>" => cell::UseStorage<3>,
        "UseReceiver" => cell::UseReceiver,
        "CellReturn" => cell::CellReturn,
        "ByteRequest" => cell::direct::ByteRequest,
        "InitialSpend" => pend::initial::InitialSpend,
        "AllocationConstruction" => allocator::AllocationConstruction,
        "Allowance" => allocator::Allowance,
        "ReturnReceipt" => allocator::ReturnReceipt,
        "FlatStorage" => flat::FlatStorage,
        "Flat" => flat::Flat,
        "SlotStorage<1>" => flat::SlotStorage<1>,
        // Keep the single-slot series for historical comparisons and report
        // a multi-slot pool for the S2 Data/Care representation.
        "HeldAt" => flat::HeldAt,
        "SlotStorage<8>" => flat::SlotStorage<8>,
        "ContentStorage<1>" => flat::ContentStorage<1>,
        "SlotOperation" => flat::SlotOperation,
        "SlotRequest" => flat::SlotRequest,
        "FlatConversion<2>" => flat::FlatConversion<2>,
        "FlatConversion<32>" => flat::FlatConversion<32>,
        "PayloadSlot" => copy::PayloadSlot,
        "CareRequest" => flat::CareRequest,
        "CareSlice" => flat::CareSlice,
        "CareCopy" => flat::CareCopy,
        "CareZero" => flat::CareZero,
        "FlatRetirement" => flat::FlatRetirement,
        "RecoveryReceiver" => flat::RecoveryReceiver,
        "FlatReturn" => flat::FlatReturn,
        "FlatDelete" => flat::FlatDelete,
        "HoldingSlot<FlatPermit>" => pend::HoldingSlot<flat::FlatPermit>,
        "PendId" => pend::PendId,
        "EdgeMaterial" => pend::EdgeMaterial,
        "HoldingAccess<CellPermit, Observe>" => pend::HoldingAccess<cell::CellPermit,pend::Observe>,
        "StorageBorrow" => pend::StorageBorrow,
        "BranchRevoker" => pend::BranchRevoker,
        "Sweep" => pend::Sweep,
        "RootIndex<1>" => pend::RootIndex<1>,
        "RootIndex<4>" => pend::RootIndex<4>,
        "PoolReference<Pend<CellPermit>>" => allocator::pool::Reference<'static, pend::Pend<cell::CellPermit>>,
        "ProjectedReference<()>" => allocator::pool::ProjectedReference<'static, ()>,
        "TurnWorkspace<3>" => TurnWorkspace<'static, 3>,
        "TurnWorkspace<14>" => TurnWorkspace<'static, 14>,
        "TurnWorkspace<39>" => TurnWorkspace<'static, 39>,
        "TurnPlan" => TurnPlan<'static, 'static>,
        "TurnAccess" => TurnAccess<'static>,
        "Supply<5>" => Supply<5>,
        "Supply<14>" => Supply<14>,
        "Supply<39>" => Supply<39>,
        "LocalStorage<5>" => LocalStorage<5>,
        "LocalStorage<14>" => LocalStorage<14>,
        "LocalStorage<39>" => LocalStorage<39>,
        "Stack<32KiB>" => Stack<{ 32 * 1024 }>,
        "Stack<192KiB>" => Stack<{ 192 * 1024 }>,
    }
    let edges = allocator::pool::Geometry::of::<pend::EdgeMaterial>(4096)
        .expect("actual relationship material fits its Pool");
    writeln!(
        output,
        "pend-edge-pool,{},{},{},{}",
        edges.slots, edges.stride, edges.alignment, edges.tail
    )
    .unwrap();
    writeln!(output, "pend-layout,authority,type,bytes,alignment").unwrap();
    writeln!(
        output,
        "pend-pool,authority,type,slots_per_4KiB,stride,alignment,tail"
    )
    .unwrap();
    authority::<()>(&mut output, "Unitless");
    authority::<cage::CageBind>(&mut output, "CageBind");
    authority::<cell::CellPermit>(&mut output, "CellPermit");
    authority::<flat::FlatPermit>(&mut output, "FlatPermit");
    authority::<nest::NestManagement>(&mut output, "NestManagement");
    authority::<nest::NestReserve>(&mut output, "NestReserve");
    authority::<nest::DeckPermit>(&mut output, "DeckPermit");
    authority::<unit::UnitPermit>(&mut output, "UnitPermit");
    authority::<copy::Permit>(&mut output, "CopyPermit");
    authority::<sign::SignPermit>(&mut output, "SignPermit");
    authority::<pend::ShutPermit>(&mut output, "ShutPermit");
}
