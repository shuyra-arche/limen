//! The actual counter admission must not be constructible by consumers.

#[cfg(contract = "register-scope")]
pub fn register<R: metal::chrono::treaty::counter::Register>() {}

#[cfg(contract = "clock-bind-scope")]
pub fn bind(
    cpu: metal::processor::treaty::ProcessorId,
    frequency: core::num::NonZeroU64,
    window: metal::memory::access::treaty::register::RegisterWindow<'static>,
    read: fn(&metal::memory::access::treaty::register::RegisterWindow<'_>) -> Option<u64>,
) {
    // A mapped native counter requires an explicit hardware guarantee.
    let _ = metal::chrono::treaty::Clock::bind_mapped(cpu, frequency, window, read);
}

#[cfg(contract = "sample-forge")]
pub fn sample() {
    let _ = metal::chrono::treaty::Sample::reported;
}

#[cfg(contract = "deadline-issue-scope")]
pub fn issue() {
    let _ = metal::chrono::treaty::Deadline::issued;
}

#[cfg(contract = "deadline-count-scope")]
pub fn decode(deadline: metal::chrono::treaty::Deadline<'_>) -> u64 {
    // Only the original clock can perform the checked conversion.
    deadline.count
}

#[cfg(contract = "clock-send")]
pub fn transfer_clock() {
    fn transfer<T: Send>() {}
    transfer::<metal::chrono::treaty::Clock>();
}

#[cfg(contract = "clock-sync")]
pub fn share_clock() {
    fn share<T: Sync>() {}
    share::<metal::chrono::treaty::Clock>();
}

#[cfg(contract = "clock-sample-unchecked")]
pub fn sample_unchecked(
    clock: &metal::chrono::treaty::Clock,
    processor: metal::processor::treaty::ProcessorId,
) {
    let _ = clock.sample_at(processor);
}

#[cfg(contract = "clock-deadline-escape")]
pub fn escape(clock: metal::chrono::treaty::Clock) -> metal::chrono::treaty::Deadline<'static> {
    clock.deadline(1)
}
