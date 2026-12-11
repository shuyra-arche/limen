//! Shared machine declarations, case collection and completion.
#![no_std]

mod machine;
mod outcome;
pub mod platform;
pub use outcome::finish;
pub use platform::Purpose;

/// A stateful image has one explicit scenario.
pub fn scenario(tests: &[&dyn Fn()]) {
    assert!(tests.is_empty(), "scenario image contains collected cases");
}

/// Run the independently collected cases on the admitted machine.
pub fn run(tests: &[&dyn Fn()]) {
    assert!(!tests.is_empty(), "compiler must collect at least one case");
    for test in tests {
        test();
    }
}
