//! External compiler contracts for the live native capture.

#[cfg(contract = "interrupt-send")]
pub fn send() {
    fn require<T: Send>() {}
    require::<metal::processor::treaty::Interrupt<'static>>();
}

#[cfg(contract = "interrupt-sync")]
pub fn sync() {
    fn require<T: Sync>() {}
    require::<metal::processor::treaty::Interrupt<'static>>();
}

#[cfg(contract = "interrupt-copy")]
pub fn copy() {
    fn require<T: Copy>() {}
    require::<metal::processor::treaty::Interrupt<'static>>();
}

#[cfg(contract = "interrupt-forge")]
pub fn forge() {
    let _ = metal::processor::treaty::Interrupt::new;
}

#[cfg(contract = "interrupt-escape")]
pub fn escape(capture: metal::processor::treaty::Interrupt<'_>) {
    fn require_static<T: 'static>(_: T) {}
    require_static(capture);
}

// A report can outlive delivery. The live fault and the choice of its
// native return remain bound to the original handler call.
use metal::processor::treaty::{PageFault, PageFaultReport};

pub fn report(fault: &PageFault<'_>) -> PageFaultReport {
    fault.report()
}

#[cfg(contract = "fault-send")]
pub fn send_fault() {
    fn require<T: Send>() {}
    require::<PageFault<'static>>();
}

#[cfg(contract = "fault-sync")]
pub fn share_fault() {
    fn require<T: Sync>() {}
    require::<PageFault<'static>>();
}

#[cfg(contract = "fault-copy")]
pub fn copy_fault() {
    fn require<T: Copy>() {}
    require::<PageFault<'static>>();
}

#[cfg(contract = "fault-escape")]
pub fn escape_fault(fault: PageFault<'_>) {
    fn require_static<T: 'static>(_: T) {}
    require_static(fault);
}

#[cfg(contract = "fault-frame-scope")]
pub fn fault_frame(fault: PageFault<'_>) {
    let _ = fault.frame;
}

#[cfg(contract = "fault-return-scope")]
pub fn fault_return(fault: PageFault<'_>) {
    *fault.returning = None;
}
