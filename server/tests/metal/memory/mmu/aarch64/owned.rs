//! Own, activate, and retire the first complete EL1 upper table tree.

use core::{arch::asm, mem::MaybeUninit, ptr};
use limen_server::basis::nest::{DeckClose, DeckPublication, Qualification};
use limen_server::basis::nest::{DeckStorage, ViewStorage};
use limen_server::metal::memory::mmu::internal::InternalFormat;
use limen_server::metal::memory::mmu::internal::{Usage, map_leaf};

use limen_server::{
    basis::{
        nest::{DeckPermit, MemoStorage, Nest, NestReserve, Progress, SpanStorage},
        pend::{HoldingSlot, RootSupply},
    },
    entry::boot::{Boot, Retirement},
    metal::{
        memory::mmu::{
            internal::aarch64::{context::Controls, installation::admit_inactive_upper},
            treaty::{LeafAccess, Memory},
        },
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{ByteLength, InternalAddress, PhysicalAddress, PhysicalRange};

use super::super::memory::{self, extent};

#[path = "../internal/mapping.rs"]
mod mapping;
#[path = "../internal/owned.rs"]
mod tree;
use tree::Tree;
pub(super) const PAGES: usize = tree::PAGES + 8;
#[path = "../../../../basis/ordinary_ram/supply.rs"]
mod cell_supply;
#[path = "../../../../basis/pend/supply.rs"]
mod pend_supply;
#[path = "../../../../basis/pend/records.rs"]
mod records;
use limen_server::basis::flat::FlatPermit;
static mut FLAT_SUPPLY: pend_supply::Storage<FlatPermit> = pend_supply::Storage::new();
static mut RESERVE_SUPPLY: pend_supply::Storage<NestReserve> = pend_supply::Storage::new();
static mut CONTEXT_SUPPLY: pend_supply::Storage<DeckPermit> = pend_supply::Storage::new();
static mut PUSH_SUPPLY: records::Storage<limen_server::basis::nest::delivery::Push> =
    records::Storage::new();
static mut PULL_SUPPLY: records::Storage<limen_server::basis::nest::delivery::Pull> =
    records::Storage::new();

const PAGE: u64 = 4096;
const UPPER: u64 = 0xffff_0000_0000_0000;
const OUTPUT: u64 = 0x0000_ffff_ffff_f000;
const MEMORY_ATTRIBUTES: u64 = 0xff00_0000_0000_0180;

#[repr(C, align(4096))]
struct Witness([u64; 512]);

static WITNESS: Witness = Witness([0x50f1_0ace_d000_4321; 512]);
static REPLACEMENT: Witness = Witness([0x8c11_772e_3210_6543; 512]);
static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPPINGS: MemoStorage<1> = MemoStorage::new();
static mut PROJECTIONS: ViewStorage<1> = ViewStorage::new();
static mut CONTEXTS: DeckStorage<1> = DeckStorage::new();

fn translation(address: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!("at s1e1r, {}", "isb", "mrs {}, par_el1",
            in(reg) address, out(reg) result, options(nostack));
    }
    result
}

fn write_translation(address: u64) -> u64 {
    let result: u64;
    unsafe {
        asm!("at s1e1w, {}", "isb", "mrs {}, par_el1",
            in(reg) address, out(reg) result, options(nostack));
    }
    result
}

fn verify_lower_writable(range: PhysicalRange) {
    let start = range.start().get();
    let end = range.end().get();
    for page in (start..end).step_by(PAGE as usize) {
        let first = write_translation(page);
        let last = write_translation(page + PAGE - 1);
        assert_eq!(first & (OUTPUT | 1), page);
        assert_eq!(last & (OUTPUT | 1), page);
        assert_eq!(first & MEMORY_ATTRIBUTES, last & MEMORY_ATTRIBUTES);
    }
}

/// # Safety
/// The fixture owns the original unexposed grant and its writable lower
/// mapping. The lower walk remains resident and is the only live walk.
pub(super) unsafe fn check(boot: &Boot<'_>, range: PhysicalRange, evidence: &Retirement) {
    verify_lower_writable(range);
    let original = unsafe { Controls::current() };
    let (mut control, profile) = unsafe { admit_inactive_upper(boot.processor()) }.unwrap();
    let mut tree =
        unsafe { Tree::prepare(boot, range, evidence, InternalFormat::Aarch64(profile), 19) };
    let [leaf, _, _, root] = tree.nodes;

    let lower = ptr::from_ref(&WITNESS).addr() as u64;
    let original_witness = translation(lower);
    assert_eq!(original_witness & 1, 0);
    let witness = original_witness & OUTPUT;
    assert!(boot.image().covers(extent(witness, witness + PAGE)));
    assert_ne!(translation(UPPER) & 1, 0);
    unsafe {
        map_leaf(
            leaf.store,
            leaf.id,
            0,
            PhysicalAddress::new(witness),
            LeafAccess::ReadOnly,
            Memory::Normal,
            Fast,
        )
    }
    .unwrap();
    tree.link([0, 0, 0]);
    let context_funding = unsafe {
        (&mut *(&raw mut CONTEXT_SUPPLY)).fund(
            tree.allowance,
            extent(range.end().get() - 12 * PAGE, range.end().get() - 10 * PAGE),
            memory::mapped,
        )
    };
    let context_supply = context_funding.pend;
    let charged = tree.allowance.balance().unwrap();

    let root_address = root.store.material(root.id).unwrap().1.start().get();
    let mut active = unsafe { Usage::prepare(root.store, root.id, &mut control, Fast) }.unwrap();
    let mut retired = None;
    assert!(
        unsafe { root.store.retire_private(root.id, &mut retired, Fast) }.is_err()
            && retired.is_none()
    );
    unsafe { active.install() }.unwrap();
    let current = unsafe { Controls::current() };
    assert_eq!(current.ttbr1, root_address);
    assert_eq!(current.ttbr0, original.ttbr0);
    const UPPER_FIELDS: u64 = 0xffbf << 16;
    assert_eq!(current.tcr & !UPPER_FIELDS, original.tcr & !UPPER_FIELDS);
    assert_eq!(current.mair, original.mair);
    assert_eq!(current.sctlr, original.sctlr);
    assert_eq!(translation(lower), original_witness);
    let on_upper = translation(UPPER);
    assert_eq!(on_upper & (OUTPUT | 1), witness);
    assert_eq!(
        on_upper & MEMORY_ATTRIBUTES,
        original_witness & MEMORY_ATTRIBUTES
    );
    assert_ne!(write_translation(UPPER) & 1, 0);
    let value: u64;
    // Raw register load avoids fabricating a second Rust reference. The
    // descriptor and actual native AT prove the original, immutable page.
    unsafe { asm!("ldr {}, [{}]", out(reg) value, in(reg) UPPER, options(nostack, readonly)) };
    assert_eq!(value, WITNESS.0[0]);

    // Retain the actual live leaf slot, not a second private byte borrow.
    use limen_server::{
        metal::memory::mmu::internal::TranslationPhase, metal::memory::mmu::treaty::SwitchError,
    };
    let address = InternalAddress::new(UPPER + PAGE);
    let target = PhysicalAddress::new(witness);
    let mut edit = active
        .prepare_translation(
            address,
            target,
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast,
        )
        .unwrap();
    assert_eq!(edit.phase(), TranslationPhase::Prepared);
    assert!(matches!(
        active.prepare_translation(
            address,
            target,
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast
        ),
        Err(limen_server::basis::cell::table::TableError::Occupied)
    ));
    assert_eq!(unsafe { active.restore() }, Err(SwitchError::Current));
    unsafe { active.install_translation(&mut edit, Fast) }.unwrap();
    assert_eq!(edit.phase(), TranslationPhase::Active);
    let value: u64;
    unsafe {
        asm!("ldr {}, [{}]", out(reg) value, in(reg) address.get(), options(nostack, readonly))
    };
    assert_eq!(value, WITNESS.0[0]);
    use super::super::shared_root;
    let peer = shared_root::start(&mut active, address.get(), WITNESS.0[0], REPLACEMENT.0[0]);
    let claimant = shared_root::claim::hold(&mut active);
    unsafe { active.remove_translation(&mut edit, Fast) }.unwrap();
    assert_ne!(edit.phase(), TranslationPhase::Removed);
    assert_eq!(unsafe { active.restore() }, Err(SwitchError::Current));
    shared_root::advance(2);
    // The installed peer already acknowledged Break, but the separately
    // claimed position has not proved either installation or withdrawal.
    unsafe { active.remove_translation(&mut edit, Fast) }.unwrap();
    assert_ne!(edit.phase(), TranslationPhase::Removed);
    assert!(!claimant.returned());
    for node in tree.nodes {
        assert_eq!(node.store.locate(node.allocation), Ok(Some(node.id)));
    }
    shared_root::claim::close(claimant);
    unsafe { active.remove_translation(&mut edit, Fast) }.unwrap();
    assert_eq!(edit.phase(), TranslationPhase::Removed);
    limen_server::metal::platform::boot::treaty::write(
        "PASS Arm Break: installed peer confirmed, last claim retained until native withdrawal, then original edit completed\n",
    );
    assert_ne!(translation(address.get()) & 1, 0);
    let lower_replacement = ptr::from_ref(&REPLACEMENT).addr() as u64;
    let replacement_translation = translation(lower_replacement);
    assert_eq!(replacement_translation & 1, 0);
    let replacement_physical = replacement_translation & OUTPUT;
    assert!(
        boot.image()
            .covers(extent(replacement_physical, replacement_physical + PAGE))
    );
    assert_ne!(replacement_physical, witness);
    let mut replacement = active
        .prepare_translation(
            address,
            PhysicalAddress::new(replacement_physical),
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast,
        )
        .unwrap();
    // Repeated retirement of the original cannot cancel the replacement.
    unsafe { active.remove_translation(&mut edit, Fast) }.unwrap();
    unsafe { active.install_translation(&mut replacement, Fast) }.unwrap();
    assert_ne!(replacement.phase(), TranslationPhase::Active);
    shared_root::advance(3);
    unsafe { active.install_translation(&mut replacement, Fast) }.unwrap();
    assert_eq!(replacement.phase(), TranslationPhase::Active);
    peer.close();
    shared_root::advance(4);
    assert!(peer.returned());
    let value: u64;
    unsafe {
        asm!("ldr {}, [{}]", out(reg) value, in(reg) address.get(), options(nostack, readonly))
    };
    assert_eq!(value, REPLACEMENT.0[0]);
    unsafe { active.remove_translation(&mut replacement, Fast) }.unwrap();
    let mut cancelled = active
        .prepare_translation(
            address,
            target,
            ByteLength::new(PAGE),
            LeafAccess::ReadOnly,
            Fast,
        )
        .unwrap();
    unsafe { active.remove_translation(&mut cancelled, Fast) }.unwrap();
    assert_eq!(cancelled.phase(), TranslationPhase::Removed);

    assert!(root.store.unlink_child(root.id, 0, Fast).is_err());
    assert!(active.finish(Fast).is_err());
    assert_eq!(tree.allowance.balance(), Ok(charged));

    static mut ASSOCIATIONS: limen_server::basis::nest::LinkStorage<1> =
        limen_server::basis::nest::LinkStorage::new();
    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPPINGS),
                &mut *(&raw mut PROJECTIONS),
                &mut *(&raw mut CONTEXTS),
                &mut *(&raw mut ASSOCIATIONS),
            )
            .unwrap(),
        )
    };
    static mut REQUESTS: limen_server::basis::nest::RecoveryRequests<3> =
        limen_server::basis::nest::RecoveryRequests::new();
    nest.track_recovery_requests(unsafe { &mut *(&raw mut REQUESTS) })
        .unwrap();
    static mut RECOVERY_SOURCES: limen_server::basis::nest::RecoveryStorage<1> =
        limen_server::basis::nest::RecoveryStorage::new();
    nest.track_recovery_sources(unsafe { &mut *(&raw mut RECOVERY_SOURCES) })
        .unwrap();
    static PAGER: HoldingSlot<DeckPermit> = HoldingSlot::new();
    static QUALIFICATION: Qualification = Qualification::new();
    static PROCESSOR_SOURCE: limen_server::cross::custody::internal::Source =
        limen_server::cross::custody::internal::Source::new(&QUALIFICATION);
    static mut EFFECTS: limen_server::cross::custody::internal::Effects<1> =
        limen_server::cross::custody::internal::Effects::new();
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    use limen_server::basis::{
        cage::{CageStorage, ObjectRoots},
        nest::{NestClose, NestDestination},
    };
    static HOME: CageStorage = CageStorage::new();
    static mut ROOTS: ObjectRoots<16> = ObjectRoots::new();
    // The guest lends these permanent positions exclusively to this Nest.
    static NEST_CLOSE: NestClose = NestClose::with_roots(unsafe { &mut *(&raw mut ROOTS) });
    let home = HOME.create().unwrap();
    let destination = NestDestination::new(home.directory(), &NEST_CLOSE);
    let (mut owner, pager, _, _object) = nest
        .publish(
            destination,
            active,
            effects,
            &PROCESSOR_SOURCE,
            {
                static CLOSE: DeckClose = DeckClose::new();
                DeckPublication::new(RootSupply::new(context_supply, &PAGER), &CLOSE)
            },
            limen_server::metal::sync::treaty::TurnMode::Fast,
        )
        .ok()
        .unwrap();
    let spare_start = range.start().get() + 6 * PAGE;
    let data_start = (spare_start + 3 * PAGE).next_multiple_of(2 * PAGE);
    let data = extent(data_start, data_start + 2 * PAGE);
    let staging = extent(range.end().get() - PAGE, range.end().get());
    let issue_material = extent(range.end().get() - 4 * PAGE, range.end().get() - PAGE);
    let flat_material = extent(range.end().get() - 8 * PAGE, range.end().get() - 6 * PAGE);
    let cell_material = extent(range.end().get() - 6 * PAGE, range.end().get() - 4 * PAGE);
    let reserve_material = extent(range.end().get() - 10 * PAGE, range.end().get() - 8 * PAGE);
    let push_material = extent(range.end().get() - 14 * PAGE, range.end().get() - 13 * PAGE);
    let pull_material = extent(range.end().get() - 13 * PAGE, range.end().get() - 12 * PAGE);
    assert!(!data.overlaps(push_material) && !data.overlaps(pull_material));
    assert!(!data.overlaps(reserve_material));
    assert!(!data.overlaps(cell_material) && !data.overlaps(flat_material));
    assert!(range.covers(data) && !data.overlaps(staging) && !data.overlaps(issue_material));
    let [middle, left, right] = core::array::from_fn(|index| {
        let start = spare_start + index as u64 * PAGE;
        unsafe {
            tree.prepare_node(
                InternalFormat::Aarch64(profile),
                usize::from(index == 0),
                extent(start, start + PAGE),
            )
        }
    });
    let expanded = tree.allowance.balance().unwrap();
    assert_eq!(
        expanded.occupied().get(),
        charged.occupied().get() + 3 * PAGE
    );
    let dynamic_address = UPPER + (1 << 30) + (1 << 21) - PAGE;
    let head = (middle.store, middle.id);
    let funding = unsafe { cell_supply::fund(tree.allowance, cell_material, memory::mapped) };
    let flat_funding = unsafe {
        (&mut *(&raw mut FLAT_SUPPLY)).fund(tree.allowance, flat_material, memory::mapped)
    };
    let reserve_funding = unsafe {
        (&mut *(&raw mut RESERVE_SUPPLY)).fund(tree.allowance, reserve_material, memory::mapped)
    };
    let push = unsafe {
        (&mut *(&raw mut PUSH_SUPPLY)).fund(
            tree.allowance,
            push_material,
            memory::mapped,
            context_funding.edges.pool,
        )
    };
    let pull = unsafe {
        (&mut *(&raw mut PULL_SUPPLY)).fund(
            tree.allowance,
            pull_material,
            memory::mapped,
            context_funding.edges.pool,
        )
    };
    unsafe {
        mapping::check(
            &mut owner,
            nest,
            pager,
            None,
            tree.allowance,
            data,
            staging,
            issue_material,
            funding.pend,
            flat_funding.pend,
            reserve_funding.pend,
            context_supply,
            (push.pend, pull.pend),
            dynamic_address,
            &[head],
            &[
                (head, 0, (left.store, left.id)),
                (head, 1, (right.store, right.id)),
            ],
            memory::mapped,
            |address| {
                let physical = data_start + (address - dynamic_address);
                let observed = translation(address);
                // PAR_EL1 reports the translated physical page, not the
                // original byte offset within that page.
                assert_eq!(observed & (OUTPUT | 1), physical & OUTPUT);
                assert_eq!(
                    observed & MEMORY_ATTRIBUTES,
                    translation(physical) & MEMORY_ATTRIBUTES
                );
                let value: u64;
                asm!("ldr {}, [{}]", out(reg) value, in(reg) address, options(nostack, readonly));
                value
            },
            |address, value| {
                let physical = data_start + (address - dynamic_address);
                assert_eq!(write_translation(address) & (OUTPUT | 1), physical & OUTPUT);
                asm!("str {}, [{}]", in(reg) value, in(reg) address, options(nostack));
            },
            |address, physical, observed| {
                let expected = profile
                    .leaf(
                        physical,
                        0,
                        limen_server::metal::memory::mmu::treaty::Privilege::Kernel,
                        LeafAccess::ReadOnly,
                        Memory::Normal,
                    )
                    .unwrap();
                assert_eq!(observed, expected);
                assert_eq!(translation(address) & (OUTPUT | 1), physical.get());
                assert_ne!(write_translation(address) & 1, 0);
            },
        )
    };
    assert_ne!(translation(dynamic_address) & 1, 0);
    assert_ne!(translation(dynamic_address + PAGE) & 1, 0);
    unsafe {
        pull.finish();
        push.finish();
        reserve_funding.finish();
        flat_funding.finish();
        funding.finish();
    }
    assert_eq!(tree.allowance.balance(), Ok(expanded));
    unsafe {
        mapping::check_pruning(
            &mut owner,
            tree.allowance,
            dynamic_address,
            &[head],
            &[
                (head, 0, (left.store, left.id)),
                (head, 1, (right.store, right.id)),
            ],
        )
    };
    for node in tree.spares.iter().flatten() {
        assert_eq!(node.store.locate(node.allocation), Ok(None));
    }
    assert_eq!(tree.allowance.balance(), Ok(charged));
    assert_ne!(translation(dynamic_address) & 1, 0);
    assert_ne!(translation(dynamic_address + PAGE) & 1, 0);
    assert_eq!(translation(UPPER) & 1, 0);
    mapping::context_authority::settle(nest, owner.id(), context_supply);
    unsafe { context_funding.finish() };
    owner.begin_delete().unwrap();
    owner.begin_drain().unwrap();
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Pending));
    assert_eq!(unsafe { Controls::current() }, original);
    assert_ne!(translation(UPPER) & 1, 0);
    for _ in 0..48 {
        if unsafe { owner.advance_retirement() }.unwrap() == Progress::Retired {
            break;
        }
    }
    assert_eq!(unsafe { owner.advance_retirement() }, Ok(Progress::Retired));
    drop(owner);
    assert_eq!(control.current().unwrap().root(), None);
    tree.settle();
    limen_server::metal::platform::boot::treaty::write(
        "PASS owned upper tables=7 active=1 access=1 original=1 retire=1 refund=4 prune=3\n",
    );
}
