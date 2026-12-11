//! The actual counter admission must not be constructible by consumers.

#[cfg(contract = "register-scope")]
pub fn register<R: limen_server::metal::chrono::treaty::counter::Register>() {}

#[cfg(contract = "clock-bind-scope")]
pub fn bind() {
    let _ = limen_server::metal::chrono::treaty::Clock::bind_mapped;
}

#[cfg(contract = "sample-forge")]
pub fn sample() {
    let _ = limen_server::metal::chrono::treaty::Sample::reported;
}

#[cfg(contract = "deadline-issue-scope")]
pub fn issue() {
    let _ = limen_server::metal::chrono::treaty::Deadline::issued;
}

#[cfg(contract = "deadline-count-scope")]
pub fn decode() {
    let _ = limen_server::metal::chrono::treaty::Clock::count_for;
}
