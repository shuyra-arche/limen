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
