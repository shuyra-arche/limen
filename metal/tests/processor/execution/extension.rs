//! Two independently retained group sets on a single processor.
use metal::processor::treaty::{
    ProcessorId,
    extension::{ClaimError, NativeSegment, Supply},
};

#[derive(Default)]
struct Groups([usize; 2]);

// All state belongs to this segment. Neither group remains accessible to a
// different owner across a pause. No native hardware is involved.
unsafe impl NativeSegment for Groups {
    fn reset(&mut self) {
        self.0 = [0, 0];
    }
    unsafe fn run(&mut self, pause: &mut dyn FnMut()) -> Option<usize> {
        self.0[0] += 1;
        pause();
        self.0[1] += 1;
        Some(self.0[0] * 10 + self.0[1])
    }
}

fn supply(cpu: ProcessorId) -> &'static Supply {
    let groups = Box::leak(Box::new(Groups::default()));
    Box::leak(Box::new(unsafe {
        Supply::from_segment(groups, None, cpu, None)
    }))
}

#[test]
fn rejection_and_retirement_do_not_reset_another_suspended_owner() {
    let cpu = ProcessorId::new(2);
    let (a, b) = (supply(cpu), supply(cpu));
    assert!(matches!(
        a.claim(ProcessorId::new(3)),
        Err(ClaimError::Processor)
    ));
    let first = a.claim(cpu).unwrap();
    let second = b.claim(cpu).unwrap();
    let value = unsafe {
        a.run(&mut || {
            assert!(matches!(a.claim(cpu), Err(ClaimError::Busy)));
            assert_eq!(b.run(&mut || {}), Some(11));
        })
    };
    assert_eq!(value, Some(11));
    drop(second);
    let replacement = b.claim(cpu).unwrap();
    assert_eq!(unsafe { b.run(&mut || {}) }, Some(11));
    assert_eq!(unsafe { a.run(&mut || {}) }, Some(22));
    drop(first);
    assert_eq!(unsafe { replacement.supply().run(&mut || {}) }, Some(22));
}
