//! RV64 virt image placement for the SBI handoff.

pub const IMAGE_LOAD: usize = 0x8020_0000;
pub const DTB_WINDOW_END: usize = 0x8800_0000;
