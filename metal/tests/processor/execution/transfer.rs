//! Exercise the private binding without entering privileged code.
use super::{Entry, NativeFrame, NativeSwitch, Slot, Transfer};
use core::{mem::MaybeUninit, ops::Range};

#[repr(transparent)]
struct Saved(usize);

#[repr(C)]
#[derive(Clone, Copy)]
struct Capture<const ORIGIN: usize> {
    origin: usize,
    pc: usize,
}

// The model stores only a return position. A hardware transfer on Host
// would be an error. Guest tests exercise the real assembly instead.
unsafe impl NativeSwitch for Saved {
    const PAIRED_CONTEXT: bool = false;
    const FUNDED_PEER: bool = false;
    fn initial(stack: usize, _: Entry) -> Self {
        Self(stack)
    }
    unsafe fn switch(_: *mut Self, _: *const Self, _: *const ()) {
        panic!("unexpected switch")
    }
    unsafe fn start_stack(_: usize, _: Entry, _: *const ()) -> ! {
        panic!("unexpected stack entry")
    }
}

// Both fields are initialized machine words and every bit pattern is valid.
unsafe impl<const ORIGIN: usize> NativeFrame for Capture<ORIGIN> {
    type Saved = Saved;
    const PAGE_FAULT: bool = false;
    fn admitted(&self) -> bool {
        self.origin == ORIGIN
    }
    fn instruction(&self) -> usize {
        self.pc
    }
    fn valid_for(&self, span: &Range<usize>) -> bool {
        self.admitted() && span.contains(&self.pc)
    }
    unsafe fn return_to(&mut self, saved: &Saved) {
        self.pc = saved.0;
    }
    unsafe fn resume(&self, _: *mut Saved) {
        panic!("unexpected resume")
    }
}

extern "C" fn unused(_: *const ()) -> ! {
    unreachable!()
}

#[test]
fn a_retained_copy_survives_projection_and_equal_layout_does_not_grant_entry() {
    type Binding = Transfer<Slot<usize>, Slot<[usize; 2]>>;
    let binding = Binding::bind::<Capture<7>>();
    let other = Binding::bind::<Capture<9>>();
    let mut live = Slot(MaybeUninit::new([7, 41]));
    let retained = live;
    assert_eq!((other.instruction)(&live), None);
    assert!(!(other.valid_for)(&live, &(40..42)));
    assert!((binding.valid_for)(&live, &(40..42)));
    assert!(!(binding.valid_for)(&live, &(40..41)));
    let saved = (binding.initial)(80, unused);
    unsafe { (binding.project)(&mut live, &saved) };
    assert_eq!((binding.instruction)(&live), Some(80));
    assert_eq!((binding.instruction)(&retained), Some(41));
    assert!(!binding.page_fault && !binding.paired_context && !binding.funded_peer);
}

// Exercise the native continuation's private admission logic with the same
// two-word binding. No host test may actually switch a stack or project a CPU.
#[path = "../../../src/processor/execution/continuation.rs"]
#[expect(
    dead_code,
    reason = "host admission tests never enter the native dispatcher"
)]
mod continuation;

mod backend {
    pub(super) type Saved = super::Slot<usize>;
    pub(super) type Frame = super::Slot<[usize; 2]>;
}

mod transfer {
    use super::{Capture, Transfer, backend};

    pub(super) fn current() -> &'static Transfer<backend::Saved, backend::Frame> {
        static BINDING: Transfer<backend::Saved, backend::Frame> = Transfer::bind::<Capture<7>>();
        &BINDING
    }
}

#[test]
fn same_processor_and_pc_do_not_make_irq_and_fault_returns_interchangeable() {
    use crate::{
        model::InternalAddress,
        processor::treaty::{PageFaultCause, PageFaultOrigin, PageFaultReport, ProcessorId},
    };
    use continuation::{Continuation, NativeOrigin};

    let unit = Continuation::new();
    let processor = ProcessorId::new(2);
    let frame = Slot(MaybeUninit::new([7, 41]));
    let fault = PageFaultReport {
        processor,
        origin: PageFaultOrigin::Supervisor,
        pc: InternalAddress::new(41),
        address: InternalAddress::new(4096),
        cause: PageFaultCause::Load,
        #[cfg(all(
            target_arch = "riscv64",
            any(limen_image = "elf", limen_image = "pecoff")
        ))]
        satp: 0,
    };
    let span = 41..42;

    // The test owns this inactive slot throughout. Model a second capture
    // at exactly the same instruction as soon as the first return starts.
    unsafe {
        unit.retain_native(NativeOrigin::Interrupt, processor, &frame);
        assert!(!unit.permits_fault_resume(fault));
        assert!(unit.permits_recovery(processor, &span));
        unit.with_recovery(core::ptr::null(), |_| {
            assert!(!unit.suspended());
            unit.retain_native(NativeOrigin::SupervisorFault, processor, &frame);
        });
        assert!(!unit.permits_recovery(processor, &span));
        assert!(unit.permits_fault_resume(fault));
        unit.with_fault(fault, |_, retry| assert_eq!(retry, Some(span)));
        assert!(!unit.suspended());
        assert!(!unit.permits_fault_resume(fault));
    }
}
