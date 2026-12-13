//! External compiler contracts for the accepted native timer capture.

#[cfg(contract = "timer-receipt-send")]
pub fn send() {
    fn require<T: Send>() {}
    require::<metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-sync")]
pub fn sync() {
    fn require<T: Sync>() {}
    require::<metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-copy")]
pub fn copy() {
    fn require<T: Copy>() {}
    require::<metal::interrupt::treaty::TimerReceipt<'static>>();
}

#[cfg(contract = "timer-receipt-forge")]
pub fn forge(capture: metal::processor::treaty::Interrupt<'_>) {
    let _ = metal::interrupt::treaty::TimerReceipt { capture };
}

#[cfg(contract = "timer-receipt-escape")]
pub fn escape(receipt: metal::interrupt::treaty::TimerReceipt<'_>) {
    fn require_static<T: 'static>(_: T) {}
    require_static(receipt);
}

#[cfg(contract = "stop-without-receipt")]
pub fn stop(
    dispatchers: &metal::processor::treaty::DispatchSet<
        limen_server::basis::room::Occupancy,
    >,
    capture: metal::processor::treaty::Interrupt<'_>,
    occupancy: limen_server::basis::room::Occupancy,
) {
    let _ = dispatchers.request_stop(capture, occupancy);
}

#[cfg(contract = "timer-receipt-issue-scope")]
pub fn issue(capture: metal::processor::treaty::Interrupt<'_>) {
    let _ = metal::interrupt::treaty::TimerReceipt::accepted(capture);
}

#[cfg(contract = "timer-receipt-borrow-scope")]
pub fn borrow<'frame>(
    receipt: metal::interrupt::treaty::TimerReceipt<'frame>,
) -> &'frame metal::processor::treaty::Interrupt<'frame> {
    // A native receiver may inspect its capture only while holding the receipt.
    receipt.interrupt()
}

#[cfg(contract = "timer-receipt-borrow-mut-scope")]
pub fn borrow_mut(receipt: &mut metal::interrupt::treaty::TimerReceipt<'_>) {
    let _ = receipt.interrupt_mut();
}

#[cfg(contract = "stop-source-unqualified")]
pub fn unqualified() {
    let _ = metal::interrupt::treaty::StopSource::new(());
}

#[cfg(contract = "stop-failure-size")]
pub fn oversized_failure() {
    let _ = metal::interrupt::treaty::StopFailure::new([0u8; 25]);
}

#[cfg(contract = "stop-failure-alignment")]
pub fn over_aligned_failure() {
    #[repr(align(16))]
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Aligned(u8);
    let _ = metal::interrupt::treaty::StopFailure::new(Aligned(0));
}

#[cfg(contract = "stop-failure-thread-safety")]
pub fn non_transferable_failure(pointer: *const u8) {
    let _ = metal::interrupt::treaty::StopFailure::new(pointer);
}

#[cfg(contract = "stop-failure-lifetime")]
pub fn borrowed_failure(value: &u8) -> metal::interrupt::treaty::StopFailure {
    metal::interrupt::treaty::StopFailure::new(value)
}

#[cfg(all(target_arch = "x86_64", contract = "relative-reminder-stop"))]
pub fn relative(timer: metal_x86_64::interrupt::apic::CountdownTimer<'_, '_>) {
    let _ = metal::interrupt::treaty::StopSource::new(timer);
}

#[cfg(contract = "timer-receipt-reissue")]
pub unsafe fn duplicate(capture: metal::processor::treaty::Interrupt<'_>) {
    let first = unsafe { metal::interrupt::treaty::TimerReceipt::accepted(capture) };
    let _second = unsafe { metal::interrupt::treaty::TimerReceipt::accepted(capture) };
    drop(first);
}
