//! The EL1 vector already qualifies the interrupt class.
use super::super::Frame;
use crate::processor::{execution::runtime::Interrupt, executor::local};
pub(in crate::processor::execution) type Source = ();
impl Interrupt<'_> {
    pub(in crate::processor::execution) fn timer_eligible(&self) -> bool {
        let () = self.source;
        true
    }
}

pub(in crate::processor::execution) extern "C" fn dispatch(frame: &mut Frame) -> bool {
    if (super::super::execution().transfer.instruction)(frame).is_none() {
        return false;
    }
    let Some((processor, runtime)) = local::interrupt_local() else {
        return false;
    };
    runtime.deliver(processor, frame, ());
    true
}
