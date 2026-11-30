//! External compiler contracts for the accepted native timer capture.

#[cfg(contract = "timer-receipt-send")]
pub fn send() {
    fn require<T: Send>() {}
    require::<limen_server::metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-sync")]
pub fn sync() {
    fn require<T: Sync>() {}
    require::<limen_server::metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-copy")]
pub fn copy() {
    fn require<T: Copy>() {}
    require::<limen_server::metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-forge")]
pub fn forge(capture: limen_server::metal::processor::treaty::Interrupt<'_>) {
    let _ = limen_server::metal::interrupt::treaty::TimerReceipt { capture };
}

#[cfg(contract = "timer-receipt-escape")]
pub fn escape(receipt: limen_server::metal::interrupt::treaty::TimerReceipt<'_>) {
    fn require_static<T: 'static>(_: T) {}
    require_static(receipt);
}

#[cfg(contract = "stop-without-receipt")]
pub fn stop(
    dispatchers: &limen_server::metal::processor::treaty::DispatchSet<
        limen_server::basis::room::Occupancy,
    >,
    capture: limen_server::metal::processor::treaty::Interrupt<'_>,
    occupancy: limen_server::basis::room::Occupancy,
) {
    let _ = limen_server::cross::execution::request_stop(dispatchers, capture, occupancy);
}

#[cfg(contract = "timer-receipt-issue-scope")]
pub fn issue(capture: limen_server::metal::processor::treaty::Interrupt<'_>) {
    let _ = unsafe { limen_server::metal::interrupt::treaty::TimerReceipt::accepted(capture) };
}

#[cfg(contract = "timer-receipt-extract-scope")]
pub fn extract(receipt: limen_server::metal::interrupt::treaty::TimerReceipt<'_>) {
    let _ = receipt.into_interrupt();
}

#[cfg(contract = "stop-source-unqualified")]
pub fn unqualified() {
    let _ = limen_server::metal::interrupt::treaty::StopSource::new(());
}

#[cfg(all(target_arch = "x86_64", contract = "relative-reminder-stop"))]
pub fn relative(timer: limen_server::metal::interrupt::x86_64::internal::apic::CountdownTimer<'_, '_>) {
    let _ = limen_server::metal::interrupt::treaty::StopSource::new(timer);
}
