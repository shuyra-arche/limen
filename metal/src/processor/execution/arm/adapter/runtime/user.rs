//! Bounded EL0 integer steps with a synchronous supervisor return.

use crate::{memory::mmu::treaty::Context, processor::execution::runtime::RuntimeTrap};

pub(in crate::processor) use crate::processor::execution::arm::UserFrame as Frame;
pub(in crate::processor) fn supports(context: Context) -> bool {
    let integer = unsafe { (super::super::execution().integer_user)() };
    context.is_current() && integer && RuntimeTrap::current().is_some_and(RuntimeTrap::stop_ready)
}

pub(in crate::processor::execution) unsafe fn step(
    context: Context,
    frame: &mut Frame,
) -> Option<()> {
    if !supports(context) {
        return None;
    }
    unsafe { (super::super::execution().enter_user)(frame) };
    Some(())
}
