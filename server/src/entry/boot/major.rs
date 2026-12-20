//! The unique Major owns admission, the frozen layout, founding and Seal.
//! A machine can change roots and abandon its stack between these steps.
use super::{Boot, Departure, Payload, Supply, founding, minor, seal::Seal, startup::Startup};
use crate::{
    basis::{cage::CageOwner, mapping::DeckPermit, pend::HoldingAccess},
    cross::{custody::internal::Binding, participation},
    units::{
        dispatch::Dispatch,
        request::{self, FirstUser},
    },
};
use crate::{
    basis::{mapping::NestClose, material::CellPermit, pend::PendPool},
    utils::allocator::treaty::RegionDescription,
};
use core::{marker::PhantomData, mem::MaybeUninit};
use metal::{
    memory::mmu::internal::layout::{Input, Pages, Plan, Processor},
    processor::treaty::{InitialEntry, RuntimeEntry, Terminal},
};
use metal::{
    memory::{access::treaty::ram::MappedRange, mmu::internal::PAGE_BYTES},
    model::{ByteLength, PhysicalRange},
};

/// Machine operations for the admitted processor set.
///
/// # Safety
/// Preserve all resident storage across root changes. Each native start
/// must publish its input before entering the designated processor exactly
/// once. Only retire storage for which all machine readers have departed.
pub unsafe trait Platform<const B: usize>: Sized + 'static {
    /// # Safety
    /// Called once, before loans from the permanent arenas.
    unsafe fn reserve(boot: &Boot<'_>) -> (Self, Geometry, Memory<B>);
    /// # Safety
    /// Called only on the selected peer on its mapped dispatcher stack.
    unsafe fn install_minor(processor: usize);
    fn retire(departure: Departure);
}

/// Early material supplied by the image. These are physical windows,
/// permanent storage and evidence, with no issued Server authority.
pub struct Memory<const B: usize> {
    pub early: super::Retirement,
    pub delayed: &'static [RegionDescription],
    pub regions: &'static mut [Option<RegionDescription>],
    pub metadata: PhysicalRange,
    pub tables: PhysicalRange,
    pub decks: PhysicalRange,
    pub cells: PhysicalRange,
    pub capacity: super::Capacity,
    pub slots: &'static mut [super::TableStorage<B>],
    pub mapped: unsafe fn(PhysicalRange) -> MappedRange<'static>,
    pub close: &'static NestClose,
}

pub struct Geometry {
    pub input: Input<'static>,
    pub retained: &'static [Pages],
    pub protected: Pages,
    pub position: &'static mut MaybeUninit<Plan<'static>>,
}

/// The original launch, issued only after successful layout validation.
pub struct Successor<P, const B: usize> {
    cage: &'static CageOwner,
    kernel: &'static mut super::KernelCandidate<2>,
    usage: &'static mut Option<super::Resident>,
    destination: Option<&'static mut MaybeUninit<super::KernelRoot>>,
    decks: &'static PendPool<DeckPermit>,
    cells: &'static PendPool<CellPermit>,
    access: Option<(Binding, HoldingAccess<DeckPermit>)>,
    seal: Seal,
    plan: &'static Plan<'static>,
    peers: &'static [Processor<'static>],
    terminal: Terminal,
    platform: PhantomData<P>,
}

pub struct Workload<const S: usize, const A: usize, const P: usize, const D: usize> {
    pub user: &'static mut super::KernelRoot,
    pub direct: super::Direct,
    pub supply: Supply<S, A, P, D>,
    pub payload: Payload,
    pub time: fn() -> u64,
    pub ticks_per_second: u64,
}

pub fn major<P: Platform<B>, const B: usize>(
    admission: metal::boot::treaty::Admission<'_>,
    enter: fn(P, &Boot<'_>, super::Tables<B>, Successor<P, B>, InitialEntry) -> !,
) -> ! {
    use crate::basis::cage::CageStorage;
    static HOME: CageStorage = CageStorage::new();
    let mut boot = Boot::from_major(admission);
    let initial = boot.take_major();
    let seed = boot.take_root_cage_seed().unwrap();
    let processor = metal::processor::treaty::ProcessorId::new(boot.processor());
    let (machine, geometry, memory) = unsafe { P::reserve(&boot) };
    let Geometry {
        input,
        retained,
        protected,
        position,
    } = geometry;
    assert_eq!(input.major, processor);
    let peers = input.processors.get(1..).expect("missing Major");
    let plan = super::layout::prepare(input, retained, &[protected]).expect("Runtime Layout");
    let plan = position.write(plan);

    // No root loan or permanent record issue before the complete windows
    // are frozen. Platform retains only borrowed admission facts.
    static mut CAGE: MaybeUninit<CageOwner> = MaybeUninit::uninit();
    static mut ARENA: super::Arena = super::Arena::new();
    static mut DECKS: super::metadata::Pair<DeckPermit> = super::metadata::Pair::new();
    static mut CELLS: super::metadata::Pair<CellPermit> = super::metadata::Pair::new();
    static mut STORAGE: super::KernelStorage<2, 2, 2, 2> = super::KernelStorage::new();
    static mut CANDIDATE: MaybeUninit<super::KernelCandidate<2>> = MaybeUninit::uninit();
    static mut USAGE: Option<super::Resident> = None;
    static mut DESTINATION: MaybeUninit<super::KernelRoot> = MaybeUninit::uninit();
    let mut regions = boot
        .regions(
            ByteLength::new(PAGE_BYTES),
            Some(&memory.early),
            memory.regions,
        )
        .expect("initial RAM");
    let ranges = [memory.metadata, memory.tables, memory.decks, memory.cells];
    let required = ranges[1..]
        .iter()
        .try_fold(0u64, |total, r| total.checked_add(r.length().get()))
        .expect("initial allowance overflow");
    assert!(required <= memory.capacity.bytes);
    assert!(
        memory.decks.length().get() >= 2 * PAGE_BYTES
            && memory.cells.length().get() >= 2 * PAGE_BYTES
    );
    for (i, range) in ranges.iter().enumerate() {
        assert!(
            range.start().get().is_multiple_of(PAGE_BYTES)
                && range.end().get().is_multiple_of(PAGE_BYTES)
        );
        assert!(
            regions
                .entries()
                .any(|region| region.physical.covers(*range))
        );
        assert!(!ranges[..i].iter().any(|other| range.overlaps(*other)));
        assert!(
            range.end().get() <= protected.start()
                || u128::from(range.start().get()) >= protected.end()
        );
    }
    // The original Major is the sole issuer. All receivers remain at their
    // final addresses across a possibly non-returning native transition.
    let mut tables = unsafe {
        (&mut *(&raw mut ARENA)).establish(
            &mut regions,
            memory.delayed,
            memory.metadata,
            memory.tables,
            memory.capacity,
            memory.slots,
            memory.mapped,
        )
    }
    .expect("initial source");
    tables.layout = Some((plan, protected));
    let decks =
        unsafe { (&mut *(&raw mut DECKS)).install(tables.allowance, memory.decks, memory.mapped) }
            .expect("Deck records");
    let cells =
        unsafe { (&mut *(&raw mut CELLS)).install(tables.allowance, memory.cells, memory.mapped) }
            .expect("Cell records");
    let cage = unsafe { (&mut *(&raw mut CAGE)).write(seed.publish(&HOME).ok().unwrap()) };
    let kernel = unsafe {
        (&mut *(&raw mut CANDIDATE)).write(
            (&mut *(&raw mut STORAGE))
                .prepare(memory.close)
                .expect("Kernel Nest"),
        )
    };
    let successor = Successor {
        cage,
        kernel,
        decks,
        cells,
        access: None,
        usage: unsafe { &mut *(&raw mut USAGE) },
        destination: Some(unsafe { &mut *(&raw mut DESTINATION) }),
        plan,
        seal: Seal::from_boot(processor, boot.stack_range(), boot.physical_stacks()[0]),
        peers,
        terminal: boot.terminal(),
        platform: PhantomData,
    };
    enter(
        machine,
        &boot,
        tables,
        successor,
        initial.expect("initial entry"),
    )
}

struct Transfer {
    user: core::cell::Cell<Option<&'static mut super::KernelRoot>>,
    waiting: core::cell::Cell<Option<&'static mut crate::units::loader::Loaded>>,
    startup: Startup,
    seal: Seal,
    dispatch: Dispatch,
    peers: &'static [minor::Launch],
}

impl<P: Platform<B>, const B: usize> Successor<P, B> {
    pub fn decks(&self) -> &'static PendPool<DeckPermit> {
        self.decks
    }
    pub fn cells(&self) -> &'static PendPool<CellPermit> {
        self.cells
    }

    /// Install only the original prepared control. The pending Usage is
    /// resident before the first write and on every rejected publication.
    /// # Safety
    /// Both native paths and the full frozen layout remain accessible.
    #[inline(never)]
    pub unsafe fn activate(
        &mut self,
        usage: super::Resident,
    ) -> &'static mut crate::cross::custody::internal::Custody<'static, 'static> {
        use crate::{
            basis::mapping::Qualification, cross::custody::internal::Source,
            utils::sync::treaty::TurnMode::Fast,
        };
        static QUALIFICATION: Qualification = Qualification::new();
        static SOURCE: Source = Source::new(&QUALIFICATION);
        assert!(self.access.is_none() && self.usage.is_none());
        let active = self.usage.insert(usage);
        unsafe { active.retain_layout(self.plan) }.expect("frozen layout");
        if let Err(error) = unsafe { active.install() } {
            self.terminal
                .reject(format_args!("Kernel root installation {error:?}"))
        }
        let installed = self
            .kernel
            .publish(self.usage, &SOURCE, self.cage, self.decks, Fast)
            .unwrap_or_else(|error| {
                self.terminal
                    .reject(format_args!("Kernel Nest publication {error:?}"))
            });
        self.access = Some((installed.custody.execution_binding(), installed.permit));
        &mut self
            .destination
            .take()
            .expect("unique Kernel root")
            .write(installed)
            .custody
    }

    /// # Safety
    /// The installed root must provide the admitted image and stacks.
    /// Close the only writer after encoding Start, before starting the
    /// peers. The installed Direct mappings cover the full delayed inputs
    /// and remain stable for the lifetime of their pools. The supplied
    /// access must correspond to each exclusive, freshly issued Plot.
    /// Retain each additional User root, frozen program and switch path
    /// through Loader retirement. Close every Start writer before wake.
    /// Transfer all obligations off the original Major frames.
    pub unsafe fn installed<const S: usize, const A: usize, const N: usize, const D: usize>(
        self,
        initial: InitialEntry,
        workload: Workload<S, A, N, D>,
        arguments: &mut [u8],
        close: impl FnOnce(),
        mut wake: impl FnMut(
            &'static metal::processor::treaty::LaunchRecord,
            usize,
            fn(usize, usize) -> !,
            usize,
        ) -> minor::Delivery,
    ) -> ! {
        let Workload {
            user,
            direct,
            supply,
            payload,
            time,
            ticks_per_second,
        } = workload;
        let (binding, grant) = self.access.expect("published Kernel Nest");
        let Self {
            mut seal, terminal, ..
        } = self;
        assert!(D == self.peers.len() + 1 && N >= D && supply.launches.len() == self.peers.len());
        assert!(
            supply
                .launches
                .iter()
                .zip(self.peers)
                .all(|(launch, p)| launch.id == p.id)
        );

        let pools = unsafe { direct.install(self.plan) }.expect("Direct metadata");
        let mut waiting = None;
        let (startup, dispatch, launches) = founding::found(
            &mut seal,
            initial,
            binding,
            grant,
            user,
            terminal,
            payload,
            supply,
            pools,
            arguments,
            &mut waiting,
        );
        close();
        seal.check(startup).expect("initial Room");
        let peers = unsafe { minor::publish(launches, dispatch) };
        static mut ENTRY: MaybeUninit<RuntimeEntry<Transfer>> = MaybeUninit::uninit();
        // Both records have exactly one writer, the original Major.
        let entry = unsafe {
            (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
                arrive::<P, B>,
                Transfer {
                    user: core::cell::Cell::new(Some(user)),
                    waiting: core::cell::Cell::new(waiting),
                    startup,
                    seal,
                    dispatch,
                    peers,
                },
            ))
        };
        for peer in peers {
            let delivery = wake(
                peer.record,
                peer.id.get(),
                minor::enter::<P, B>,
                peer.argument(),
            );
            peer.record_delivery(delivery);
        }
        for peer in peers {
            peer.wait(time, ticks_per_second);
        }
        entry.input().seal.check(startup).expect("prepared Room");
        unsafe { participation::run_in(dispatch.set, binding, entry) }.unwrap()
    }
}

fn arrive<P: Platform<B>, const B: usize>(transfer: &'static Transfer) -> ! {
    let Transfer {
        user,
        waiting,
        startup,
        seal,
        dispatch,
        peers,
    } = transfer;
    let departure = seal.commit(*startup).unwrap_or_else(|error| {
        dispatch
            .terminal
            .reject(format_args!("Boot Seal: {error:?}"))
    });
    request::install_first(FirstUser {
        user: startup.user,
        kernel: startup.kernel,
        submit: startup.submit,
        position: startup.position,
        service: &startup.service,
    });
    native_fixture!(@observe { super::observer::sealed(*dispatch,seal.check(*startup)); });
    P::retire(departure);
    for peer in *peers {
        peer.release();
    }
    native_fixture!(@observe { super::observer::wait_peer(); });
    participation::attach_in(dispatch.room, dispatch.set, startup.binding).expect("major Attach");
    native_fixture!(@observe { super::observer::attached(); });
    dispatch.run(
        Some(user.take().expect("unique local installation")),
        waiting.take().map(|list| (startup.position, list)),
    )
}
