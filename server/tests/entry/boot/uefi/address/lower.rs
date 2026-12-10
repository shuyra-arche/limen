//! The single Arm Major adopts an owned Lower root beneath its retained Upper.
use core::{
    fmt::Write,
    mem::MaybeUninit,
    ptr::{self, NonNull},
};
use limen_server::{
    basis::{
        nest::{
            self, DeckClose, DeckPermit, DeckPublication, DeckStorage, LinkStorage, MemoStorage,
            Nest, NestClose, NestDestination, SpanStorage, ViewStorage,
        },
        pend::{HoldingSlot, RootSupply},
    },
    cross::custody::internal::{Custody, Effects, Source},
    metal::{
        memory::mmu::{
            internal::{
                QualifiedRoot, Usage,
                aarch64::{context::Controls, installation::admit_boot_lower},
            },
            table::TableProgress,
            treaty::{LocalContext, SwitchError},
        },
        platform::boot::treaty,
        sync::treaty::TurnMode::Fast,
    },
};
use limen_treaty::model::{NestAddress, NestRange};

use super::super::{PAGE, TOP};
use super::{
    PeerStartup, Plan,
    memory::{extent, mapped},
    native, pend, private_stack,
};

#[path = "lower_peer.rs"]
mod peer;
#[path = "lower_round_trip.rs"]
pub(in super::super) mod round_trip;
#[path = "lower_unit.rs"]
mod unit;

const PRIVATE: u64 = private_stack::GUARD;
static CLOSE: NestClose = NestClose::new();
static DECK_CLOSE: DeckClose = DeckClose::new();
static HOLDING: HoldingSlot<DeckPermit> = HoldingSlot::new();
static QUALIFICATION: nest::Qualification = nest::Qualification::new();
static SOURCE: Source = Source::new(&QUALIFICATION);
static mut RECORDS: pend::Storage<DeckPermit> = pend::Storage::new();
static mut EFFECTS: Effects<1> = Effects::new();
static mut SPANS: SpanStorage<1> = SpanStorage::new();
static mut MAPS: MemoStorage<1> = MemoStorage::new();
static mut VIEWS: ViewStorage<1> = ViewStorage::new();
static mut DECKS: DeckStorage<1> = DeckStorage::new();
static mut LINKS: LinkStorage<1> = LinkStorage::new();
static mut NEST: MaybeUninit<Nest> = MaybeUninit::uninit();

#[inline(never)]
pub(super) fn adopt(plan: &mut Plan, upper: &'static mut Custody<'static, 'static>) -> ! {
    // Hold the original Upper writer in place for this whole scope. It is
    // neither duplicated nor queried as a locally editable Context after
    // the full control pair changes.
    let upper = &*upper;
    let high = native::HIGH;
    let original = unsafe { Controls::current() };
    assert_eq!(original.ttbr0, plan.lower as u64);
    assert_eq!(original.ttbr1, plan.formal as u64);
    assert_eq!(
        upper.observe_deck(upper.context()).unwrap().root,
        Some(plan.tree.nodes[3].id)
    );

    let start = plan.window.start().get();
    let range =
        |first: u64, end: u64| extent(start + first * PAGE as u64, start + end * PAGE as u64);
    let wrong = Controls {
        ttbr1: 0,
        ..original
    };
    assert!(matches!(
        unsafe {
            admit_boot_lower(
                plan.processor,
                wrong,
                high + native::LOWER_SWITCH,
                TOP - 32,
                native::VECTOR,
            )
        },
        Err(SwitchError::Current)
    ));
    assert!(matches!(
        unsafe { admit_boot_lower(plan.processor, original, 0x400000, TOP - 32, native::VECTOR) },
        Err(SwitchError::Scope)
    ));
    assert!(matches!(
        unsafe { admit_boot_lower(plan.processor, original, high, TOP - 32, native::VECTOR) },
        Err(SwitchError::Scope)
    ));
    let (control, format) = unsafe {
        admit_boot_lower(
            plan.processor,
            original,
            high + native::LOWER_SWITCH,
            TOP - 32,
            native::VECTOR,
        )
    }
    .unwrap();
    let root = unsafe {
        plan.tree
            .prepare_node(native::internal(format), 3, range(9, 10))
    };
    let anchor = plan
        .runtime
        .is_none()
        .then(|| round_trip::map_anchor(plan, format, root));
    let expected = root.store.material(root.id).unwrap().1.start();
    let funding =
        unsafe { (&mut *(&raw mut RECORDS)).fund(plan.tree.allowance, range(10, 12), mapped) };
    static mut CONTROL: MaybeUninit<LocalContext<'static>> = MaybeUninit::uninit();
    let control = unsafe { (&mut *(&raw mut CONTROL)).write(control) };
    let predecessor = NonNull::new(core::ptr::with_exposed_provenance_mut(plan.lower)).unwrap();
    let wrong_page = NonNull::new(core::ptr::with_exposed_provenance_mut(plan.upper)).unwrap();
    assert!(
        unsafe { Usage::prepare_boot_lower(root.store, root.id, &mut *control, wrong_page, Fast) }
            .is_err()
    );
    let startup = match plan.startup.take() {
        Some(PeerStartup::Unit(startup)) => unit::check(
            plan,
            format,
            anchor.expect("original K witness tree"),
            startup,
            control,
            original,
            &funding,
        ),
        Some(PeerStartup::Native(startup)) => Some(startup),
        None => None,
    };
    if let Some(startup) = startup {
        peer::check(plan, format, root, startup);
        assert_eq!(unsafe { Controls::current() }, original);
    } else if plan.runtime.is_none() {
        // The Lower-only fixture also returns to the exact old pair before
        // publishing. The same actual CellPage remains owned and reusable.
        let mut trial = unsafe {
            Usage::prepare_boot_lower(root.store, root.id, &mut *control, predecessor, Fast)
        }
        .unwrap();
        unsafe { trial.install() }.unwrap();
        assert_eq!(unsafe { Controls::current() }.ttbr0, expected.get());
        let paired = unsafe { Controls::current() };
        assert_eq!(
            paired,
            Controls {
                ttbr0: expected.get(),
                tcr: (original.tcr & !0x3f) | 16,
                ..original
            }
        );
        // Boot owns precisely its initial adoption and restoration. Another
        // owned Lower needs its own runtime admission even with the same Upper.
        let before = plan.tree.allowance.balance().unwrap();
        let next = unsafe {
            plan.tree
                .prepare_node(native::internal(format), 3, range(15, 16))
        };
        trial.verify_boot_refuses_owned_successor(next.store, next.id);
        assert_eq!(unsafe { Controls::current() }, paired);
        assert_eq!(root.store.locate(root.allocation), Ok(Some(root.id)));
        assert_eq!(next.store.locate(next.allocation), Ok(Some(next.id)));
        // Rejection must leave the target private. Its original owner can
        // retire it without any native switch or change to the active roots.
        let private = unsafe { QualifiedRoot::prepare(next.store, next.id, Fast) }.unwrap();
        let mut retirement = private.begin_retirement(Fast).ok().unwrap();
        while retirement.advance(Fast).unwrap() != TableProgress::Complete {}
        assert_eq!(next.store.locate(next.allocation), Ok(None));
        assert_eq!(plan.tree.allowance.balance(), Ok(before));
        assert_eq!(unsafe { Controls::current() }, paired);
        treaty::write(
            "PASS Arm Lower boot scope: refused owned successor, native pair unchanged, target returned without installation\n",
        );
        round_trip::check(plan, &mut trial, format, paired);
        unsafe { trial.restore() }.unwrap();
        assert_eq!(unsafe { Controls::current() }, original);
        trial.finish(Fast).unwrap();
    }
    let mut usage =
        unsafe { Usage::prepare_boot_lower(root.store, root.id, control, predecessor, Fast) }
            .unwrap();
    unsafe { usage.install() }.unwrap();
    let paired = unsafe { Controls::current() };
    assert_eq!(
        paired,
        Controls {
            ttbr0: expected.get(),
            tcr: (original.tcr & !0x3f) | 16,
            ..original
        }
    );
    assert_ne!(paired.ttbr0, original.ttbr0);
    // Actual firmware bytes stay reachable through the formal Upper while
    // the new Lower becomes the execution context.
    assert_eq!(
        unsafe {
            core::ptr::with_exposed_provenance::<u64>(plan.image.description).read_volatile()
        },
        plan.image.expected
    );

    let nest = unsafe {
        (&mut *(&raw mut NEST)).write(
            Nest::new(
                &mut *(&raw mut SPANS),
                &mut *(&raw mut MAPS),
                &mut *(&raw mut VIEWS),
                &mut *(&raw mut DECKS),
                &mut *(&raw mut LINKS),
            )
            .unwrap(),
        )
    };
    let effects = unsafe { &mut *(&raw mut EFFECTS) };
    let publication = DeckPublication::new(RootSupply::new(funding.pend, &HOLDING), &DECK_CLOSE);
    let (mut lower, permit, _, _) = nest
        .publish(
            NestDestination::new(plan.cage.directory(), &CLOSE),
            usage,
            effects,
            &SOURCE,
            publication,
            Fast,
        )
        .ok()
        .unwrap();
    assert_eq!(
        lower.observe_deck(lower.context()).unwrap().root,
        Some(root.id)
    );
    assert_ne!(lower.context(), upper.context());
    let page = |start| {
        NestRange::new(
            NestAddress::new(start),
            NestAddress::new(start + PAGE as u64),
        )
        .unwrap()
    };
    assert!(lower.reserve_span(page(0x400000)).is_err());
    assert!(lower.reserve_span(page(high as u64)).is_err());
    assert_eq!(
        plan.tree.allowance.balance().unwrap().occupied().get(),
        ((if plan.runtime.is_none() { 12 } else { 9 }) * PAGE) as u64
    );
    if let Some((major, terminal)) = plan.runtime.take() {
        let mapping = private_stack::map(
            &mut lower,
            &mut plan.tree,
            plan.window,
            format,
            &plan.cage,
            12,
        );
        static mut LOWER: MaybeUninit<Custody<'static, 'static>> = MaybeUninit::uninit();
        let lower = unsafe { (&mut *(&raw mut LOWER)).write(lower) };
        core::hint::black_box((upper, &funding));
        private_stack::run(major, lower, mapping, permit, terminal, paired);
    }
    let span = lower
        .reserve_span(page(PRIVATE))
        .expect("the owned Lower slot");
    assert_eq!(
        lower.missing_table(
            span,
            limen_treaty::model::InternalAddress::new(PRIVATE),
            Fast
        ),
        Ok(Some(2))
    );
    let par: u64;
    unsafe {
        core::arch::asm!("at s1e1r, {private}", "isb", "mrs {par}, par_el1",
            private = in(reg) PRIVATE, par = out(reg) par, options(nostack));
    }
    assert_eq!(par & 1, 1);
    if let Some(mut console) = treaty::console() {
        let _ = writeln!(
            console,
            "Arm owned Lower previous={:#x} formal={:#x} retained-upper={:#x} tcr={:#x}->{:#x} private-hole={PRIVATE:#x} unit-started=0",
            original.ttbr0, paired.ttbr0, paired.ttbr1, original.tcr, paired.tcr
        );
    }
    core::hint::black_box((upper, &lower, &funding));
    unsafe { native::resume(paired.ttbr0 as usize, plan.formal, plan.image) }
}

pub(super) fn branch(boot: Controls) -> NonNull<u64> {
    NonNull::new(ptr::with_exposed_provenance_mut(boot.ttbr0 as usize)).unwrap()
}

pub(super) fn admit(
    processor: usize,
    boot: Controls,
) -> limen_server::metal::memory::mmu::treaty::LocalContext<'static> {
    unsafe {
        admit_boot_lower(
            processor,
            boot,
            native::HIGH + native::LOWER_SWITCH,
            TOP - 32,
            native::VECTOR,
        )
    }
    .unwrap()
    .0
}
