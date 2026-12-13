//! Static image bindings for this processor ABI.

#[doc(hidden)]
pub use super::terminal::configure as riscv_terminal;
#[doc(hidden)]
pub use crate::processor::executor::backend::configure as riscv_startup;

#[doc(hidden)]
pub use super::configure as riscv_execution;
#[doc(hidden)]
pub use crate::processor::execution::riscv64::ExecutionSet as RiscvExecutionSet;

/// Select the native RV64 execution operations for the original Server Image.
#[macro_export]
macro_rules! limen_riscv_execution {
    ($execution:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_RISCV_EXECUTION: $crate::processor::assembly::RiscvExecutionSet =
            $crate::processor::assembly::riscv_execution::<$execution>();
    };
}
