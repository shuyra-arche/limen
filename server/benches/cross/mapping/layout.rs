//! Complete container sizes; embedded fields are not additional allocations.
//!
//! A row is a layout observation, not a claim that all rows coexist. In
//! particular, External Custody includes its one EffectStorage, whereas
//! Internal Custody and ContextSlot borrow separately supplied Effects.
use core::{
    fmt::Write,
    mem::{align_of, size_of},
};
use limen_server::{
    basis::{cage, cell, copy, flat, nest, pend, sign, unit},
    cross::mapping::{external, fixed, internal},
    metal::{
        memory::{allocator::treaty as allocator, mmu},
        processor::treaty::{LocalStorage, Stack},
        sync::treaty::{Supply, TurnAccess, TurnPlan, TurnWorkspace},
    },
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
    let mut output =
        limen_server::metal::platform::boot::treaty::console().expect("original target console");
    writeln!(output, "layout,type,bytes,alignment").unwrap();
    macro_rules! rows {
        ($($name:literal => $ty:ty),* $(,)?) => { $(row::<$ty>(&mut output, $name);)* };
    }
    rows! {
        "Nest" => nest::Nest,
        "ContextStorage<0>" => nest::ContextStorage<0>,
        "ContextStorage<1>" => nest::ContextStorage<1>,
        "ContextStorage<3>" => nest::ContextStorage<3>,
        "MappingStorage<0>" => nest::MappingStorage<0>,
        "MappingStorage<1>" => nest::MappingStorage<1>,
        "MappingStorage<2>" => nest::MappingStorage<2>,
        "ProjectionStorage<0>" => nest::ProjectionStorage<0>,
        "ProjectionStorage<1>" => nest::ProjectionStorage<1>,
        "ProjectionStorage<3>" => nest::ProjectionStorage<3>,
        "SpanStorage<0>" => nest::SpanStorage<0>,
        "SpanStorage<1>" => nest::SpanStorage<1>,
        "AssociationStorage<0>" => nest::AssociationStorage<0>,
        "AssociationStorage<1>" => nest::AssociationStorage<1>,
        "AssociationStorage<3>" => nest::AssociationStorage<3>,
        "MemberStorage<0>" => nest::MemberStorage<0>,
        "MemberStorage<1>" => nest::MemberStorage<1>,
        "MemberStorage<2>" => nest::MemberStorage<2>,
        "ExclusionStorage<1>" => nest::ExclusionStorage<1>,
        "ExclusionStorage<2>" => nest::ExclusionStorage<2>,
        "RecoveryStorage<1>" => nest::RecoveryStorage<1>,
        "RecoveryRequests<1>" => nest::RecoveryRequests<1>,
        "RecoveryRequests<3>" => nest::RecoveryRequests<3>,
        "Qualification" => nest::Qualification,
        "QualificationId" => nest::QualificationId,
        "AssociationId" => nest::AssociationId,
        "CustodyPosition" => nest::CustodyPosition,
        "NestClose" => nest::NestClose,
        "ContextClose" => nest::ContextClose,
        "HoldingSlot<NestManagement>" => pend::HoldingSlot<nest::NestManagement>,
        "HoldingSlot<NestReserve>" => pend::HoldingSlot<nest::NestReserve>,
        "HoldingSlot<ContextPermit>" => pend::HoldingSlot<nest::ContextPermit>,
        "MappingRetirement" => nest::MappingRetirement,
        "ProjectionRetirement" => nest::ProjectionRetirement,
        "ProtectCompletion" => nest::ProtectCompletion,
        "InternalCustody" => internal::Custody<'static, 'static>,
        "RootCustody" => internal::RootCustody,
        "InternalSource" => internal::Source,
        "ContextSlot" => internal::ContextSlot,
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
        "VtdTable" => mmu::table::TableStore<cell::table::CellPage, mmu::external::vtd::translation::Format>,
        "VtdBranch" => mmu::table::TableBranch<cell::table::CellPage, mmu::external::vtd::translation::Format>,
        "AmdViTable" => mmu::table::TableStore<cell::table::CellPage, mmu::external::amdvi::translation::Format>,
        "AmdViBranch" => mmu::table::TableBranch<cell::table::CellPage, mmu::external::amdvi::translation::Format>,
        "SmmuTable" => mmu::table::TableStore<cell::table::CellPage, mmu::external::smmu::translation::Format>,
        "SmmuBranch" => mmu::table::TableBranch<cell::table::CellPage, mmu::external::smmu::translation::Format>,
        "VtdDirectory" => mmu::external::vtd::directory::Table,
        "VtdBinding" => Option<mmu::external::vtd::binding::Binding>,
        "VtdSequence" => mmu::external::vtd::binding::Sequence,
        "AmdViDirectory" => mmu::external::amdvi::directory::Table,
        "AmdViQueue" => mmu::external::amdvi::queue::Queue,
        "AmdViCompletion" => mmu::external::amdvi::queue::Completion,
        "AmdViBinding" => Option<mmu::external::amdvi::binding::Binding>,
        "AmdViAdmissions" => mmu::external::amdvi::binding::Admissions,
        "SmmuEntry" => mmu::external::smmu::directory::Entry,
        "SmmuQueue" => mmu::external::smmu::queue::Ring,
        "SmmuBinding" => Option<mmu::external::smmu::Binding>,
        "SmmuSequence" => mmu::external::smmu::Sequence,
        "CellPage" => cell::table::CellPage,
        "CellSlot" => cell::CellSlot,
        "PrivateCell" => cell::PrivateCell,
        "CellObject" => cell::CellObject,
        "ObjectSlot<CellObject>" => cage::ObjectSlot<cell::CellObject>,
        "CageStorage" => cage::CageStorage,
        "CellPermit" => cell::CellPermit,
        "HoldingSlot<CellPermit>" => pend::HoldingSlot<cell::CellPermit>,
        "HoldingAccess<CellPermit>" => pend::HoldingAccess<cell::CellPermit>,
        "AccessRequest" => cell::AccessRequest,
        "AccessStorage<0>" => cell::AccessStorage<0>,
        "AccessStorage<1>" => cell::AccessStorage<1>,
        "AccessStorage<2>" => cell::AccessStorage<2>,
        "AccessStorage<3>" => cell::AccessStorage<3>,
        "AccessPreparation" => cell::AccessPreparation,
        "CellReturn" => cell::CellReturn,
        "ByteRequest" => cell::direct::ByteRequest,
        "InitialSpend" => pend::initial::InitialSpend,
        "AllocationConstruction" => allocator::AllocationConstruction,
        "Allowance" => allocator::Allowance,
        "ReturnReceipt" => allocator::ReturnReceipt,
        "FlatSlot" => flat::FlatSlot,
        "Flat" => flat::Flat,
        "HoldingStorage<1>" => flat::HoldingStorage<1>,
        // Keep the single-slot series for historical comparisons and report
        // a multi-slot pool for the S2 Data/Care representation.
        "SlotId" => flat::SlotId,
        "HeldAt" => flat::HeldAt,
        "HoldingStorage<8>" => flat::HoldingStorage<8>,
        "ContentStorage<1>" => flat::ContentStorage<1>,
        "HoldingRequest" => flat::HoldingRequest,
        "MaintenanceRequest" => flat::MaintenanceRequest,
        "MaintenanceSlice" => flat::MaintenanceSlice,
        "MaintenanceCopy" => flat::MaintenanceCopy,
        "MaintenanceZero" => flat::MaintenanceZero,
        "FlatRetirement" => flat::FlatRetirement,
        "FlatReturn" => flat::FlatReturn,
        "FlatDelete" => flat::FlatDelete,
        "HoldingSlot<FlatPermit>" => pend::HoldingSlot<flat::FlatPermit>,
        "PendId" => pend::PendId,
        "EdgeMaterial" => pend::EdgeMaterial,
        "HoldingLocator<CellPermit>" => pend::HoldingLocator<cell::CellPermit>,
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
    authority::<nest::ContextPermit>(&mut output, "ContextPermit");
    authority::<unit::UnitPermit>(&mut output, "UnitPermit");
    authority::<copy::Permit>(&mut output, "CopyPermit");
    authority::<sign::SignPermit>(&mut output, "SignPermit");
    authority::<pend::ShutPermit>(&mut output, "ShutPermit");
}
