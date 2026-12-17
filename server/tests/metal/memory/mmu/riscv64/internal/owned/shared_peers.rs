//! Independently advance two paid participants at each publication boundary.
use super::*;
use core::sync::atomic::{
    AtomicPtr, AtomicUsize,
    Ordering::{Acquire, Release},
};
use guest::LocalStorage;
use limen_server::cross::custody::internal::{
    Binding, Custody, DeckSlot, Effects, Progress as CpuProgress, SharedAssociations,
};
use {
    limen_server::utils::sync::treaty::Supply,
    metal::{
        description::treaty::devicetree::DeviceTree,
        memory::mmu::{internal::Peer, treaty::SwitchError},
        processor::treaty::{LaunchRecord, RiscvCpus, RuntimeEntry, Stack, Startup},
    },
};

// The first secondary also claims and retires a complete Deck. Its
// unoptimized withdrawal path exceeds 32 KiB. Check the low page after
// the transfer so frame growth cannot silently overwrite Peer records.
const MARK: u8 = 0xa5;
static STACKS: [Stack<{ 64 * 1024 }>; 2] = [const { Stack::new() }; 2];
// Both resident dispatchers can execute the same 23-participant Initial Open.
static SENDER: LocalStorage<23> = LocalStorage::with_idle(Supply::new());
static DELAYED: LocalStorage<5> = LocalStorage::with_idle(Supply::new());
static MINORS: [LaunchRecord; 2] = [
    LaunchRecord::new(&STACKS[0], &SENDER),
    LaunchRecord::new(&STACKS[1], &DELAYED),
];
static mut SLOTS: [MaybeUninit<Peer>; 2] = [const { MaybeUninit::uninit() }; 2];
static mut REPLACEMENT: MaybeUninit<Peer> = MaybeUninit::uninit();

struct Input {
    original: &'static Peer,
    firmware: core::ops::Range<usize>,
    satp: Context,
    rendezvous: &'static Rendezvous,
    delay_install: bool,
}

#[repr(usize)]
#[derive(Clone, Copy)]
pub(super) enum Step {
    Begin = 1,
    Install,
    Break,
    Make,
    Unmap,
    Withdraw,
    DeckInstalled,
    SenderInstalled,
    CopyReturned,
    GrantsReturned,
    CallsReturned,
    SenderRetired,
    DeckRetired,
    DeckReassigned,
    ClaimReplacement,
    RejectClosed,
    ReturnClosed,
    AcceptDeck,
    ReturnDeck,
}

struct Rendezvous {
    command: AtomicUsize,
    done: AtomicUsize,
    replacement: AtomicPtr<Peer>,
}

static SIGNALS: [Rendezvous; 2] = [const {
    Rendezvous {
        command: AtomicUsize::new(0),
        done: AtomicUsize::new(0),
        replacement: AtomicPtr::new(core::ptr::null_mut()),
    }
}; 2];

pub(super) fn hart(boot: &Boot<'_>, index: usize) -> usize {
    (0..(SHARE_PEERS + 1))
        .filter(|hart| {
            *hart != boot.processor()
                && *hart != smp::peer()
                && boot
                    .riscv_cpus()
                    .cpu(*hart as u64)
                    .is_some_and(|c| c.enabled())
        })
        .nth(index)
        .expect("actual enabled secondary hart")
}

fn offer(
    owner: &mut Custody<'_, '_>,
    hart: usize,
    slot: &'static mut MaybeUninit<Peer>,
) -> &'static Peer {
    let mut associations = SharedAssociations::<SHARE_ASSOCIATIONS>::new();
    unsafe {
        owner.share_installed_deck::<SHARE_VIEWS, SHARE_MEMBERS, SHARE_TURNS>(
            owner
                .prepare_shared_offer::<SHARE_VIEWS, SHARE_MEMBERS, _>(&mut associations)
                .unwrap(),
            hart,
            slot,
        )
    }
    .unwrap()
}

pub(super) fn start(owner: &mut Custody<'_, '_>, boot: &Boot<'_>, index: usize) -> &'static Peer {
    let hart = hart(boot, index);
    let slot = unsafe { &mut *(&raw mut SLOTS).cast::<MaybeUninit<Peer>>().add(index) };
    let original = offer(owner, hart, slot);
    let input = Input {
        original,
        firmware: boot.device_tree().unwrap(),
        satp: Context::current().unwrap(),
        rendezvous: &SIGNALS[index],
        delay_install: index == 1,
    };
    let hsm = boot
        .sbi_services()
        .hart_state_management()
        .unwrap()
        .unwrap();
    let base = STACKS[index].range().start;
    unsafe { core::ptr::write_bytes(base as *mut u8, MARK, PAGE as usize) };
    // The minor copies every field before publishing its first acknowledgement.
    unsafe {
        MINORS[index].start(
            hart,
            worker,
            core::ptr::from_ref(&input).expose_provenance(),
            &mut Startup::Sbi(hsm),
        )
    }
    .unwrap();
    wait(&SIGNALS[index], Step::Begin);
    original
}

pub(super) fn claim_replacement(owner: &mut Custody<'_, '_>, boot: &Boot<'_>) -> &'static Peer {
    let original = offer(owner, hart(boot, 1), unsafe {
        &mut *(&raw mut REPLACEMENT)
    });
    SIGNALS[1]
        .replacement
        .store(core::ptr::from_ref(original).cast_mut(), Release);
    advance(1, Step::ClaimReplacement);
    original
}

struct Transfer {
    nest: &'static NestStorage,
    id: nest::DeckId,
    physical: PhysicalAddress,
    previous: Binding,
}

static TRANSFER: AtomicPtr<Transfer> = AtomicPtr::new(core::ptr::null_mut());

pub(super) fn accept_deck(
    nest: &'static NestStorage,
    id: nest::DeckId,
    physical: PhysicalAddress,
    previous: Binding,
) {
    let transfer = Transfer {
        nest,
        id,
        physical,
        previous,
    };
    TRANSFER.store(core::ptr::from_ref(&transfer).cast_mut(), Release);
    advance(0, Step::AcceptDeck);
}

fn start_dispatcher(control: metal::memory::mmu::treaty::LocalContext<'static>) -> ! {
    static mut CONTROL: MaybeUninit<metal::memory::mmu::treaty::LocalContext<'static>> =
        MaybeUninit::uninit();
    static mut RUNTIME: MaybeUninit<RuntimeEntry<DeckSlot>> = MaybeUninit::uninit();
    static mut EFFECTS: Effects<1> = Effects::new();
    // This hart exclusively owns the control after the shared root withdrew.
    let control = unsafe { (&mut *(&raw mut CONTROL)).write(control) };
    let slot = DeckSlot::new(control, unsafe { &mut *(&raw mut EFFECTS) });
    let entry = unsafe { (&mut *(&raw mut RUNTIME)).write(RuntimeEntry::new(dispatch, slot)) };
    unsafe { smp::execution().dispatchers.run(entry) }.expect("sender dispatcher")
}

fn dispatch(slot: &'static DeckSlot) -> ! {
    let rendezvous = &SIGNALS[0];
    other_deck::run(slot);
    rendezvous.confirm_bare(Step::SenderRetired);
    rendezvous.confirm_bare(Step::DeckRetired);
    take_deck(rendezvous, slot);
    loop {
        core::hint::spin_loop();
    }
}

fn take_deck(rendezvous: &Rendezvous, slot: &'static DeckSlot) {
    rendezvous.receive(Step::AcceptDeck);
    let Transfer {
        nest,
        id,
        physical,
        previous,
    } = *unsafe { TRANSFER.load(Acquire).as_ref() }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    slot.claim(nest, id, &PEER_SOURCE).unwrap();
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Installed));
    assert_eq!(Context::current(), Context::paged(FORMAT, physical));
    assert_eq!(
        unsafe { (ALIAS as *const u64).read_volatile() },
        WITNESS.0[0]
    );
    limen_server::verification::check_replaced_binding(
        previous,
        slot.execution_binding(id).unwrap(),
    );
    rendezvous.acknowledge(Step::AcceptDeck);
    rendezvous.receive(Step::ReturnDeck);
    slot.begin_withdrawal(id, Fast).unwrap();
    assert!((0..8).any(|_| unsafe { slot.advance(id, Fast) }.unwrap() == CpuProgress::Returned));
    assert_eq!(Context::current(), Some(Context::BARE));
    let base = STACKS[0].range().start;
    assert!(
        (base..base + PAGE as usize).all(|at| unsafe { (at as *const u8).read_volatile() == MARK })
    );
    rendezvous.acknowledge(Step::ReturnDeck);
}

#[track_caller]
fn wait(rendezvous: &Rendezvous, step: Step) {
    smp::await_condition(
        || rendezvous.done.load(Acquire) == step as usize,
        "shared secondary hart",
    );
}
#[track_caller]
pub(super) fn advance(index: usize, step: Step) {
    let rendezvous = &SIGNALS[index];
    rendezvous.command.store(step as usize, Release);
    wait(rendezvous, step);
}

// Both harts must be Bare at each joint boundary. Only the idle hart
// can confirm Bare while the other dispatcher holds the sender Deck.
pub(super) fn check_bare(step: Step) {
    advance(0, step);
    advance(1, step);
}

impl Rendezvous {
    #[track_caller]
    fn confirm_bare(&self, step: Step) {
        self.receive(step);
        assert_eq!(Context::current(), Some(Context::BARE));
        self.acknowledge(step);
    }

    #[track_caller]
    fn receive(&self, step: Step) {
        smp::await_condition(
            || self.command.load(Acquire) == step as usize,
            "shared secondary command",
        );
    }

    fn acknowledge(&self, step: Step) {
        self.done.store(step as usize, Release);
    }
}

fn worker(hart: usize, argument: usize) -> ! {
    let input = unsafe { &*core::ptr::with_exposed_provenance::<Input>(argument) };
    let original = input.original;
    let rendezvous = input.rendezvous;
    let satp = input.satp;
    let delay_install = input.delay_install;
    let bytes = unsafe {
        core::slice::from_raw_parts(input.firmware.start as *const u8, input.firmware.len())
    };
    let tree = DeviceTree::new(bytes).unwrap();
    let cpus = RiscvCpus::read(&tree).unwrap().unwrap();
    let cpu = cpus.cpu(hart as u64).unwrap();
    let mut control = unsafe { admit_context(RiscvMmu::describe(&cpu).unwrap().unwrap()) }.unwrap();
    let mut installation = unsafe { original.bind(&mut control) }.unwrap();
    if delay_install {
        // The original claim exists, but the real SATP still names Bare.
        assert_eq!(Context::current(), Some(Context::BARE));
        rendezvous.acknowledge(Step::Begin);
        rendezvous.receive(Step::Install);
        assert_eq!(Context::current(), Some(Context::BARE));
        unsafe { installation.install() }.unwrap();
        assert_eq!(Context::current(), Some(satp));
        // This root's working image is mapped, but the edited leaf may be
        // absent. Do not use the leaf or acknowledge the edit yet.
        rendezvous.acknowledge(Step::Install);
    } else {
        unsafe { installation.install() }.unwrap();
        assert_eq!(Context::current(), Some(satp));
        assert_eq!(
            unsafe { (shared::VA as *const u64).read_volatile() },
            shared::WORD - 1
        );
        rendezvous.acknowledge(Step::Begin);
    }
    for step in [Step::Break, Step::Make, Step::Unmap] {
        rendezvous.receive(step);
        assert!(installation.synchronize().unwrap());
        if matches!(step, Step::Make) {
            shared::read_only();
        }
        rendezvous.acknowledge(step);
    }
    rendezvous.receive(Step::Withdraw);
    assert!(original.closing());
    unsafe { installation.withdraw() }.unwrap();
    assert_eq!(Context::current(), Some(Context::BARE));
    rendezvous.acknowledge(Step::Withdraw);

    rendezvous.confirm_bare(Step::DeckInstalled);
    if !delay_install {
        drop(installation);
        start_dispatcher(control);
    }
    rendezvous.confirm_bare(Step::SenderInstalled);
    rendezvous.confirm_bare(Step::CopyReturned);
    rendezvous.confirm_bare(Step::GrantsReturned);
    rendezvous.confirm_bare(Step::CallsReturned);
    rendezvous.confirm_bare(Step::SenderRetired);
    rendezvous.confirm_bare(Step::DeckRetired);
    {
        rendezvous.confirm_bare(Step::DeckReassigned);
        rendezvous.receive(Step::ClaimReplacement);
        let original = rendezvous.replacement.load(Acquire);
        // The Major publishes a distinct, permanently prepaid Peer slot.
        let replacement = unsafe { original.as_ref() }.unwrap();
        let mut pending = unsafe { replacement.bind(&mut control) }.unwrap();
        assert_eq!(Context::current(), Some(Context::BARE));
        rendezvous.acknowledge(Step::ClaimReplacement);
        rendezvous.receive(Step::RejectClosed);
        assert!(replacement.closing());
        assert_eq!(unsafe { pending.install() }, Err(SwitchError::Current));
        assert_eq!(Context::current(), Some(Context::BARE));
        assert!(!replacement.returned());
        rendezvous.acknowledge(Step::RejectClosed);
        rendezvous.receive(Step::ReturnClosed);
        unsafe { pending.withdraw() }.unwrap();
        assert_eq!(Context::current(), Some(Context::BARE));
        rendezvous.acknowledge(Step::ReturnClosed);
    }
    loop {
        core::hint::spin_loop();
    }
}
