//! Resident launch record and stack for one peer processor.

use core::{
    cell::UnsafeCell,
    mem::{MaybeUninit, offset_of},
    sync::atomic::{AtomicU32, Ordering},
};

use crate::processor::Masking;
use crate::processor::executor::local::{
    self, ProcessorLocalStorage,
    stack::{Stack, StackExtent},
};
use core::ops::Range;

use super::entry;

#[derive(Debug, Eq, PartialEq)]
pub enum StartError {
    /// The target is the caller or this launch record is already in use.
    Busy,
    /// No CPU owns this request. The slot may be retried.
    Rejected(isize),
    /// A command reached hardware. The slot and trampoline remain reserved.
    Unconfirmed(native::DeliveryError),
}

use super::super::backend::minor as native;

pub use native::Startup;

#[repr(u32)]
enum State {
    Idle,
    Preparing,
    Published,
    Entered,
    Ready,
}

#[repr(C)]
struct LaunchInput {
    processor: usize,
    stack: usize,
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    root: usize,
    entry: fn(usize, usize) -> !,
    argument: usize,
}

/// One peer's resident startup state, native context and original supplies.
/// An unconfirmed wake retains this record and its inputs for a late arrival.
#[repr(C)]
pub struct LaunchRecord {
    state: AtomicU32,
    input: UnsafeCell<MaybeUninit<LaunchInput>>,
    stack: StackExtent,
    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    mapped: bool,
    pub(in crate::processor::executor) context: native::MinorContext,
    local: local::Material,
}

// The state word grants exactly one writer and releases the descriptor to
// exactly one entering processor. The hardware entry is the sole stack user.
unsafe impl Sync for LaunchRecord {}

pub(crate) const PUBLISHED: u32 = State::Published as u32;
pub(crate) const ENTERED: u32 = State::Entered as u32;
pub(crate) const STATE_OFFSET: usize = offset_of!(LaunchRecord, state);
pub(crate) const PROCESSOR_OFFSET: usize =
    offset_of!(LaunchRecord, input) + offset_of!(LaunchInput, processor);
pub(crate) const STACK_OFFSET: usize =
    offset_of!(LaunchRecord, input) + offset_of!(LaunchInput, stack);
#[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
pub(crate) const ROOT_OFFSET: usize =
    offset_of!(LaunchRecord, input) + offset_of!(LaunchInput, root);
impl LaunchRecord {
    /// Final Slot address. The launch descriptor and Local remain in the
    /// permanent image, available before and after enabling translation.
    ///
    /// # Safety
    /// The supplied address is the page-aligned start of this processor's
    /// dispatcher stack within Shared. Retain the complete current
    /// translation and launch dependencies through stop or unknown delivery.
    /// On x86 retain the original firmware CR3 as the SIPI bridge, including
    /// the identity-addressed reset page and original launch descriptor.
    pub const unsafe fn mapped<S: local::LocalSupply, M: Masking>(
        address: usize,
        local: &'static ProcessorLocalStorage<S, M>,
    ) -> Self {
        Self {
            state: AtomicU32::new(State::Idle as u32),
            input: UnsafeCell::new(MaybeUninit::uninit()),
            stack: StackExtent::mapped(address, crate::processor::treaty::stack::DISPATCHER),
            #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
            mapped: true,
            context: native::minor_context(),
            local: local.material(),
        }
    }

    #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
    pub(in crate::processor::executor) fn is_mapped(&self) -> bool {
        self.mapped
    }

    #[cfg(target_arch = "riscv64")]
    pub(in crate::processor) fn active_root(&self) -> bool {
        self.ready()
            && self.mapped
            && native::root()
                .is_some_and(|root| root == unsafe { (&*self.input.get()).assume_init_ref() }.root)
    }

    /// Construct a launch record with the original fixed startup materials.
    pub const fn new<const BYTES: usize, S: local::LocalSupply, M: Masking>(
        stack: &'static Stack<BYTES>,
        local: &'static ProcessorLocalStorage<S, M>,
    ) -> Self {
        Self {
            state: AtomicU32::new(State::Idle as u32),
            input: UnsafeCell::new(MaybeUninit::uninit()),
            stack: stack.extent(),
            #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
            mapped: false,
            context: native::minor_context(),
            local: local.material(),
        }
    }

    /// Publish the complete launch, including all inputs the target may read.
    /// Called by the native startup owner before any wake command.
    pub(crate) fn publish(&self) {
        assert_eq!(self.state.load(Ordering::Relaxed), State::Preparing as u32);
        self.state.store(PUBLISHED, Ordering::Release);
    }

    /// The peer installed its local startup state. Server admission and
    /// dispatcher attachment have independent completion conditions.
    pub fn ready(&self) -> bool {
        self.state.load(Ordering::Acquire) == State::Ready as u32
    }

    pub fn stack_range(&self) -> Range<usize> {
        self.stack.range()
    }

    pub(crate) fn dispatch_extent(&self) -> StackExtent {
        self.stack.clone()
    }

    pub(crate) fn running_on(&self, processor: usize, sp: usize) -> bool {
        // Ready is terminal. Its release publishes the immutable launch input.
        self.ready()
            && self.stack_range().contains(&sp)
            && unsafe { (&*self.input.get()).assume_init_ref() }.processor == processor
    }

    /// Request startup of an exclusively owned, inactive CPU.
    ///
    /// # Safety
    /// Call on the major CPU after Boot delivery. The image, stacks, page
    /// tables and launch record must remain reserved and identity-addressable.
    /// Dedicate this stack and local supply to this record. Keep both reserved
    /// through an unconfirmed wake, or for the lifetime of the entered CPU.
    /// The caller supplies a trusted entry within the shared kernel image.
    /// The entry must fit the minor stack and accept the supplied argument.
    /// Use the firmware-verified startup method for this target. On x86, keep
    /// the SIPI page exclusive, executable and identity-mapped, and supply a
    /// delay that waits at least the requested microseconds after firmware exit.
    /// Retain the original admitted startup GDT and its code descriptor; a
    /// later Runtime installation does not replace that launch material.
    pub unsafe fn start(
        &'static self,
        processor: usize,
        entry: fn(usize, usize) -> !,
        argument: usize,
        #[cfg(target_arch = "x86_64")] method: &mut impl Startup,
        #[cfg(not(target_arch = "x86_64"))] method: &mut Startup,
    ) -> Result<(), StartError> {
        if processor
            == crate::processor::treaty::try_current_processor()
                .expect("ordinary processor entry")
                .get()
        {
            return Err(StartError::Busy);
        }
        #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
        let root = if self.is_mapped() {
            native::root().ok_or(StartError::Rejected(-2))?
        } else {
            0
        };
        self.state
            .compare_exchange(
                State::Idle as u32,
                State::Preparing as u32,
                Ordering::Acquire,
                Ordering::Relaxed,
            )
            .map_err(|_| StartError::Busy)?;
        unsafe {
            self.input.get().write(MaybeUninit::new(LaunchInput {
                processor,
                stack: self.stack.top(),
                #[cfg(any(target_arch = "riscv64", target_arch = "x86_64"))]
                root,
                entry,
                argument,
            }));
        }
        // Each native path completes its actual machine inputs before publishing.
        let result = unsafe { native::wake_minor(self, processor, method) };
        if matches!(result, Err(StartError::Rejected(_))) {
            self.state.store(State::Idle as u32, Ordering::Release);
        }
        result
    }
}

pub(crate) extern "C" fn arrive(processor: usize, record: &'static LaunchRecord) -> ! {
    let launch = unsafe { (&*record.input.get()).assume_init_ref() };
    assert_eq!(processor, launch.processor);
    // `Entered` identifies this CPU as the sole initializer of this resident
    // local record. The terminal vectors cannot observe its partial setup.
    #[cfg(target_arch = "riscv64")]
    let installed = if record.is_mapped() {
        unsafe {
            entry::install_mapped(processor, record.stack_range(), &record.local, launch.root)
        }
    } else {
        unsafe { entry::install(processor, record.stack_range(), &record.local) }
    };
    #[cfg(not(target_arch = "riscv64"))]
    let installed = unsafe { entry::install(processor, record.stack_range(), &record.local) };
    match installed {
        Ok(_) => {}
        Err(entry::Failure::Entry) => panic!("verified minor entry"),
        Err(entry::Failure::Protection) => panic!("minor processor protection is not idle"),
    }
    record.state.store(State::Ready as u32, Ordering::Release);
    (launch.entry)(processor, launch.argument)
}
