//! The unique Major owns admission, the frozen layout, founding and Seal.
//! A machine can change roots and abandon its stack between these steps.
use super::{Boot, Departure, Payload, Supply, founding, minor, seal::Seal, startup::Startup};
use crate::{
    basis::{cage::CageOwner, nest::DeckPermit, pend::HoldingAccess},
    cross::{custody::internal::Binding, participation},
    units::{
        dispatch::Dispatch,
        request::{self, FirstUser},
    },
};
use core::{marker::PhantomData, mem::MaybeUninit};
use metal::{
    memory::mmu::internal::layout::{Input, Pages, Plan, Processor},
    processor::treaty::{Major, RuntimeEntry, Terminal},
};

/// Machine operations for the admitted processor set.
///
/// # Safety
/// Preserve all resident storage across root changes. Each native start
/// must publish its input before entering the designated processor exactly
/// once. Only retire storage for which all machine readers have departed.
pub unsafe trait Platform: Sized + 'static {
    /// # Safety
    /// Called once, before loans from the permanent arenas.
    unsafe fn reserve(boot: &Boot<'_>) -> (Self, Geometry);
    /// Install the frozen windows and transfer the native owner to
    /// Successor::installed, possibly across a non-returning root switch.
    fn install(
        self,
        boot: &Boot<'_>,
        major: Major,
        cage: CageOwner,
        successor: Successor<Self>,
    ) -> !;
    /// # Safety
    /// Called only on the selected peer in its original mapped Minor.
    unsafe fn install_minor(processor: usize);
    fn retire(departure: Departure);
}

pub struct Geometry {
    pub input: Input<'static>,
    pub retained: &'static [Pages],
    pub protected: Pages,
    pub position: &'static mut MaybeUninit<Plan<'static>>,
}

/// The original launch, issued only after successful layout validation.
pub struct Successor<P> {
    seal: Seal,
    plan: &'static Plan<'static>,
    peers: &'static [Processor<'static>],
    terminal: Terminal,
    platform: PhantomData<P>,
}

pub struct Installed<const S: usize, const A: usize, const P: usize, const D: usize> {
    pub user: &'static mut super::KernelRoot,
    pub binding: Binding,
    pub grant: HoldingAccess<DeckPermit>,
    pub direct: super::Direct,
    pub supply: Supply<S, A, P, D>,
    pub payload: Payload,
    pub time: fn() -> u64,
    pub ticks_per_second: u64,
}

#[cfg(any(limen_handoff = "sbi", limen_handoff = "uefi"))]
pub fn major<P: Platform>(admission: metal::boot::treaty::Admission<'_>) -> ! {
    use crate::basis::cage::CageStorage;
    static HOME: CageStorage = CageStorage::new();
    let mut boot = Boot::from_major(admission);
    let major = boot.take_major().expect("Major");
    let seed = boot.take_root_cage_seed().unwrap();
    let processor = metal::processor::treaty::ProcessorId::new(boot.processor());
    let (machine, geometry) = unsafe { P::reserve(&boot) };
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
    let cage = seed.publish(&HOME).ok().unwrap();
    let successor = Successor {
        plan,
        seal: Seal::from_boot(processor, boot.stack_range(), boot.physical_stacks()[0]),
        peers,
        terminal: boot.terminal(),
        platform: PhantomData,
    };
    machine.install(&boot, major, cage, successor)
}

struct Transfer {
    user: core::cell::Cell<Option<&'static mut super::KernelRoot>>,
    startup: Startup,
    seal: Seal,
    dispatch: Dispatch,
    peers: &'static [minor::Launch],
}

impl<P: Platform> Successor<P> {
    /// # Safety
    /// The installed root must provide the admitted image and stacks.
    /// Close the only writer after encoding Start, before starting the
    /// peers. The installed Direct mappings cover the full delayed inputs
    /// and remain stable for the lifetime of their pools. The supplied
    /// access must correspond to each exclusive, freshly issued Plot.
    /// Transfer all obligations off the original Major frames.
    pub unsafe fn installed<const S: usize, const A: usize, const N: usize, const D: usize>(
        self,
        major: Major,
        installed: Installed<S, A, N, D>,
        arguments: &mut [u8],
        close: impl FnOnce(),
        mut wake: impl FnMut(
            &'static metal::processor::treaty::Minor,
            usize,
            fn(usize, usize) -> !,
            usize,
        ) -> minor::Delivery,
    ) -> ! {
        let Installed {
            user,
            binding,
            grant,
            direct,
            supply,
            payload,
            time,
            ticks_per_second,
        } = installed;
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
        let (startup, dispatch, launches) = founding::found(
            &mut seal, major, binding, grant, user, terminal, payload, supply, pools, arguments,
        );
        close();
        seal.check(startup).expect("initial Room");
        let peers = unsafe { minor::publish(launches, dispatch) };
        static mut ENTRY: MaybeUninit<RuntimeEntry<Transfer>> = MaybeUninit::uninit();
        // Both records have exactly one writer, the original Major.
        let entry = unsafe {
            (&mut *(&raw mut ENTRY)).write(RuntimeEntry::new(
                arrive::<P>,
                Transfer {
                    user: core::cell::Cell::new(Some(user)),
                    startup,
                    seal,
                    dispatch,
                    peers,
                },
            ))
        };
        for peer in peers {
            let delivery = wake(
                peer.minor,
                peer.id.get(),
                minor::enter::<P>,
                peer.argument(),
            );
            peer.record(delivery);
        }
        for peer in peers {
            peer.wait(time, ticks_per_second);
        }
        entry.input().seal.check(startup).expect("prepared Room");
        unsafe { participation::run_in(dispatch.set, binding, entry) }.unwrap()
    }
}

fn arrive<P: Platform>(transfer: &'static Transfer) -> ! {
    let Transfer {
        user,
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
        service: startup.service,
    });
    native_fixture!(@observe { super::observer::sealed(*dispatch,seal.check(*startup)); });
    P::retire(departure);
    for peer in *peers {
        peer.release();
    }
    native_fixture!(@observe { super::observer::wait_peer(); });
    participation::attach_in(dispatch.room, dispatch.set, startup.binding).expect("major Attach");
    native_fixture!(@observe { super::observer::attached(); });
    dispatch.run(Some(user.take().expect("unique local installation")))
}
