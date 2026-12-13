//! Static image bindings for this processor ABI.

#[doc(hidden)]
pub use crate::processor::entry::arm::StartupSet as ArmStartupSet;
#[doc(hidden)]
pub use crate::processor::executor::backend::LaunchLayout as ArmLaunchLayout;

/// Choose the native EL1 startup of this Image's original launch material.
#[macro_export]
macro_rules! limen_arm_startup {
    ($startup:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_STARTUP: $crate::processor::assembly::ArmStartupSet =
            $crate::processor::assembly::ArmStartupSet::new::<
                $crate::processor::assembly::ArmLaunchLayout,
                $startup,
            >();
    };
}

#[doc(hidden)]
pub use super::terminal::configure as arm_terminal;
#[doc(hidden)]
pub use crate::processor::entry::arm::terminal::TerminalSet as ArmTerminalSet;

/// Select the native EL1 terminal entry for the original emergency stack.
#[macro_export]
macro_rules! limen_arm_terminal {
    ($terminal:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_TERMINAL: $crate::processor::assembly::ArmTerminalSet =
            $crate::processor::assembly::arm_terminal::<$terminal>();
    };
}

#[doc(hidden)]
pub use super::configure as arm_execution;
#[doc(hidden)]
pub use crate::processor::execution::arm::ExecutionSet as ArmExecutionSet;

/// Select the native AAPCS64 continuation and IRQ entry for this Image.
#[macro_export]
macro_rules! limen_arm_execution {
    ($execution:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_ARM_EXECUTION: $crate::processor::assembly::ArmExecutionSet =
            $crate::processor::assembly::arm_execution::<$execution>();
    };
}
