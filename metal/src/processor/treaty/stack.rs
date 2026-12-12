//! Usable bytes. Hardware save areas, guard pages and alignment are additional.
pub const MAJOR: usize = 128 * 1024;
pub const MINOR: usize = 64 * 1024;
pub const TRAP: usize = 16 * 1024;
pub const PANIC: usize = 16 * 1024;
pub const EARLY_TERMINAL: usize = 16 * 1024;
pub const UNIT: usize = 16 * 1024;
