//! Usable bytes. Hardware save areas, guard pages and alignment are additional.

/// Initial construction stack for the image. After handoff the same storage
/// backs the global secondary panic stack.
pub const BOOT: usize = 128 * 1024;
/// Resident stack for each processor, including the boot processor.
/// A mapped peer also enters on this stack before dispatcher handoff.
pub const DISPATCHER: usize = 64 * 1024;
pub const TRAP: usize = 16 * 1024;
pub const PANIC: usize = 16 * 1024;
pub const EARLY_TERMINAL: usize = 16 * 1024;
pub const UNIT: usize = 16 * 1024;

// Keep existing image sources compatible with the original role-based names.
pub use BOOT as MAJOR;
pub use DISPATCHER as MINOR;
