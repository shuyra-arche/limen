//! Terminal output and shutdown from the original platform capabilities.

#[cfg(limen_target)]
use core::{
    fmt::{self, Write},
    ptr,
    sync::atomic::{AtomicPtr, Ordering},
};

#[cfg(limen_target)]
pub(crate) mod trap;
#[cfg(limen_target)]
use super::backend::terminal as native;

mod console;
pub use console::Console;

#[cfg_attr(
    not(limen_target),
    expect(
        dead_code,
        reason = "only the installed platform terminal performs output and shutdown"
    )
)]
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
