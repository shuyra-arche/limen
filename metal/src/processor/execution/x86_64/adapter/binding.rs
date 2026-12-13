//! Static image bindings for this processor ABI.

#[doc(hidden)]
pub use crate::processor::entry::x86_64::StartupSet as X86StartupSet;
#[doc(hidden)]
pub use crate::processor::executor::backend::configure as x86_startup;

/// Select the native long-mode major and SIPI entry for the original Image.
#[macro_export]
macro_rules! limen_x86_startup {
    ($startup:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_STARTUP: $crate::processor::assembly::X86StartupSet =
            $crate::processor::assembly::x86_startup::<$startup>();
    };
}

#[doc(hidden)]
pub use super::terminal::configure as x86_terminal;
#[doc(hidden)]
pub use crate::processor::entry::x86_64::TerminalSet as X86TerminalSet;

/// Select the native long-mode terminal for the original emergency stack.
#[macro_export]
macro_rules! limen_x86_terminal {
    ($terminal:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_TERMINAL: $crate::processor::assembly::X86TerminalSet =
            $crate::processor::assembly::x86_terminal::<$terminal>();
    };
}

#[doc(hidden)]
pub use super::configure as x86_execution;
#[doc(hidden)]
pub use crate::processor::execution::x86_64::ExecutionSet as X86ExecutionSet;

/// Select the native Win64, IST and User execution operations for the Image.
#[macro_export]
macro_rules! limen_x86_execution {
    ($execution:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_X86_EXECUTION: $crate::processor::assembly::X86ExecutionSet =
            $crate::processor::assembly::x86_execution::<$execution>();
    };
}
