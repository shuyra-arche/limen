//! Metal authority for bounded User entry and capture.

use crate::processor::execution::x86_64::{USER_ANCHOR_BYTES, UserSelectors};

use crate::{memory::mmu::treaty::Context, processor::execution::runtime::RuntimeTrap};

use super::super::execution;

pub(in crate::processor) use crate::processor::execution::x86_64::UserFrame as Frame;
fn runtime(context: Context) -> Option<&'static RuntimeTrap> {
    let runtime = RuntimeTrap::current()?;
    if !context.is_current() || !runtime.stop_ready() || runtime.material.user_stack.is_none() {
        return None;
    }
    if !unsafe { (execution().integer_user)() } {
        return None;
    }
    Some(runtime)
}

pub(in crate::processor) fn supports(context: Context) -> bool {
    runtime(context).is_some()
}

pub(in crate::processor::execution) unsafe fn step(
    context: Context,
    frame: &mut Frame,
) -> Option<()> {
    let runtime = runtime(context)?;
    let layout = runtime.material.layout()?;
    let (code, data) = layout.user?;
    let anchor = runtime.material.user_stack?.top() - USER_ANCHOR_BYTES;
    let selectors = UserSelectors {
        kernel_code: layout.code,
        code,
        data,
    };
    unsafe { (execution().step_user)(frame, anchor, selectors) };
    Some(())
}
