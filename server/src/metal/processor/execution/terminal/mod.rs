//! Terminal output and shutdown from the original platform capabilities.

#[cfg(limen_target)]
use core::{
    fmt::{self, Write},
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

#[cfg(all(limen_target, target_arch = "aarch64"))]
pub(in crate::metal) mod aarch64;
#[cfg(all(limen_target, target_arch = "riscv64"))]
pub(in crate::metal) mod riscv64;
#[cfg(limen_target)]
pub(crate) mod trap;
#[cfg(all(limen_target, target_arch = "x86_64"))]
pub(in crate::metal) mod x86_64;

#[cfg(all(limen_target, target_arch = "aarch64"))]
use self::aarch64 as native;
#[cfg(all(limen_target, target_arch = "riscv64"))]
use self::riscv64 as native;
#[cfg(all(limen_target, target_arch = "x86_64"))]
use self::x86_64 as native;

mod console;
pub use console::Console;

#[cfg(limen_target)]
#[derive(Clone, Copy)]
pub struct Terminal {
    output: Option<fn(u8) -> bool>,
    reset: Option<fn(bool)>,
}

// The fallback can park even before the image supplies early capabilities.
#[cfg(limen_target)]
static EMPTY: Terminal = Terminal::new(None, None);
#[cfg(limen_target)]
static EARLY: AtomicPtr<Terminal> = AtomicPtr::new(ptr::from_ref(&EMPTY).cast_mut());

#[cfg(limen_target)]
impl Terminal {
    /// Early output and reset operations owned by the trusted image.
    pub const fn new(output: Option<fn(u8) -> bool>, reset: Option<fn(bool)>) -> Self {
        Self { output, reset }
    }

    pub(crate) fn install_early(&'static self) {
        EARLY.store(ptr::from_ref(self).cast_mut(), Ordering::Release);
    }

    pub(crate) fn early() -> Self {
        // Both EMPTY and every installed terminal are immutable statics.
        unsafe { *EARLY.load(Ordering::Acquire) }
    }

    pub(in crate::metal) fn console(self) -> Option<Console> {
        self.output.map(Console::new)
    }

    pub(crate) fn reject(self, reason: fmt::Arguments<'_>) -> ! {
        if let Some(mut console) = self.console() {
            let _ = console.write_fmt(reason);
        }
        self.shutdown(false)
    }

    pub(in crate::metal) fn shutdown(self, success: bool) -> ! {
        if let Some(reset) = self.reset {
            reset(success);
        }
        native::park()
    }
}
