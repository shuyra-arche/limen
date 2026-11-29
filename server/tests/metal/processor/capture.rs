//! External compiler contracts for the live native capture.

#[cfg(contract = "interrupt-send")]
pub fn send() {
    fn require<T: Send>() {}
    require::<limen_server::metal::processor::treaty::Interrupt<'static>>();
}

#[cfg(contract = "interrupt-sync")]
pub fn sync() {
    fn require<T: Sync>() {}
    require::<limen_server::metal::processor::treaty::Interrupt<'static>>();
}

#[cfg(contract = "interrupt-copy")]
pub fn copy() {
    fn require<T: Copy>() {}
    require::<limen_server::metal::processor::treaty::Interrupt<'static>>();
}

#[cfg(contract = "interrupt-forge")]
pub fn forge() {
    let _ = limen_server::metal::processor::treaty::Interrupt::new;
}

#[cfg(contract = "interrupt-escape")]
pub fn escape(capture: limen_server::metal::processor::treaty::Interrupt<'_>) {
    fn require_static<T: 'static>(_: T) {}
    require_static(capture);
}
