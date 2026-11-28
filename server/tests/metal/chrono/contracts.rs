//! The actual counter admission must not be constructible by consumers.

#[cfg(contract = "register-scope")]
pub fn register<R: kernel::metal::chrono::treaty::counter::Register>() {}

#[cfg(contract = "clock-bind-scope")]
pub fn bind() {
    let _ = kernel::metal::chrono::treaty::Clock::bind;
}

#[cfg(contract = "sample-forge")]
pub fn sample() {
    let _ = kernel::metal::chrono::treaty::Sample::reported;
}

#[cfg(contract = "deadline-issue-scope")]
pub fn issue() {
    let _ = kernel::metal::chrono::treaty::Deadline::issued;
}

#[cfg(contract = "deadline-count-scope")]
pub fn decode() {
    let _ = kernel::metal::chrono::treaty::Clock::count_for;
}
