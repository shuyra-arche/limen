//! Actual x86_64 descriptor layouts and their pure encodings.

pub(in crate::metal) use metal::processor::entry::x86_64::{
    Descriptor, Gate, IDT_ENTRIES, TaskState, long_kernel_code, task_descriptor,
};

#[cfg(test)]
#[path = "../../../../../tests/metal/processor/description/x86_64/descriptor.rs"]
mod tests;
