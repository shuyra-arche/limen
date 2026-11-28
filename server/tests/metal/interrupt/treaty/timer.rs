//! External compiler contracts for the accepted native timer capture.

#[cfg(contract = "timer-receipt-send")]
pub fn send() {
    fn require<T: Send>() {}
    require::<kernel::metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-sync")]
pub fn sync() {
    fn require<T: Sync>() {}
    require::<kernel::metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-copy")]
pub fn copy() {
    fn require<T: Copy>() {}
    require::<kernel::metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-forge")]
pub fn forge(capture: kernel::metal::processor::treaty::Interrupt<'_>) {
    let _ = kernel::metal::interrupt::treaty::TimerReceipt { capture };
}

#[cfg(contract = "timer-receipt-escape")]
pub fn escape(receipt: kernel::metal::interrupt::treaty::TimerReceipt<'_>) {
    fn require_static<T: 'static>(_: T) {}
    require_static(receipt);
}

#[cfg(contract = "stop-without-receipt")]
pub fn stop(
    execution: &kernel::basis::execution::Execution,
    capture: kernel::metal::processor::treaty::Interrupt<'_>,
    occupancy: kernel::basis::room::Occupancy,
) {
    let _ = execution.request_stop(capture, occupancy);
}

#[cfg(contract = "timer-receipt-issue-scope")]
pub fn issue(capture: kernel::metal::processor::treaty::Interrupt<'_>) {
    let _ = unsafe { kernel::metal::interrupt::treaty::TimerReceipt::accepted(capture) };
}

#[cfg(contract = "timer-receipt-extract-scope")]
pub fn extract(receipt: kernel::metal::interrupt::treaty::TimerReceipt<'_>) {
    let _ = receipt.into_interrupt();
}

#[cfg(contract = "stop-source-unqualified")]
pub fn unqualified() {
    let _ = kernel::metal::interrupt::treaty::StopSource::new(());
}

#[cfg(all(target_arch = "x86_64", contract = "relative-reminder-stop"))]
pub fn relative(timer: kernel::metal::interrupt::x86_64::internal::apic::CountdownTimer<'_, '_>) {
    let _ = kernel::metal::interrupt::treaty::StopSource::new(timer);
}
