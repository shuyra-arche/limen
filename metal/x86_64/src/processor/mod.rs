pub mod execution;
pub mod local;
pub mod startup;
pub mod terminal;

mod protection;
pub use protection::Native;

pub(crate) fn flags() -> usize {
    let flags;
    unsafe { core::arch::asm!("pushfq", "pop {}", out(reg) flags, options(preserves_flags)) };
    flags
}
