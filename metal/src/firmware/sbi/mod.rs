//! Firmware observations and the exact SBI services selected by the image.
use super::treaty::sbi::ProbeError;

pub struct Extensions {
    pub console: bool,
    pub reset: bool,
}

/// Observations only. The linked provider is the sole source for service admission.
#[derive(Debug, Eq, PartialEq)]
pub struct Availability {
    pub hart: Result<bool, ProbeError>,
    pub timer: Result<bool, ProbeError>,
    pub ipi: Result<bool, ProbeError>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HartState {
    Started,
    Stopped,
    Other,
}

/// # Safety
/// Use the executing hart's original endpoint. Probe each service separately,
/// preserve actual firmware errors, and order IPI issue after ordinary stores.
pub unsafe trait Transport {
    /// # Safety
    /// Probe only the admitted boot environment, including before BSS initialization.
    unsafe fn extensions() -> Extensions;
    /// # Safety
    /// Probe in the original supervisor firmware environment.
    unsafe fn services() -> Result<Availability, ProbeError>;
    /// # Safety
    /// Use only the confirmed terminal service.
    unsafe fn write_byte(byte: u8) -> bool;
    /// # Safety
    /// Own shutdown and the confirmed reset service.
    unsafe fn reset(success: bool);
    /// # Safety
    /// Use the admitted hart service with a described target.
    unsafe fn state(hart: usize) -> Result<HartState, isize>;
    /// # Safety
    /// Own the target and retain its startup code, arguments and stack.
    unsafe fn start(hart: usize, address: usize, opaque: usize) -> Result<(), isize>;
    /// # Safety
    /// Settle or transfer all duties of the departing hart.
    unsafe fn stop() -> isize;
    /// # Safety
    /// Own the comparator and its original outstanding effects.
    unsafe fn set_timer(count: u64) -> Result<(), isize>;
    /// # Safety
    /// Keep the original issue record and destination until settlement.
    unsafe fn send(hart: usize) -> Result<(), isize>;
}

#[cfg(limen_firmware = "sbi")]
#[derive(Clone, Copy)]
pub struct Call {
    pub(crate) extensions: unsafe fn() -> Extensions,
    pub(super) services: unsafe fn() -> Result<Availability, ProbeError>,
    pub(crate) write_byte: unsafe fn(u8) -> bool,
    pub(crate) reset: unsafe fn(bool),
    pub(super) state: unsafe fn(usize) -> Result<HartState, isize>,
    pub(super) start: unsafe fn(usize, usize, usize) -> Result<(), isize>,
    pub(super) stop: unsafe fn() -> isize,
    pub(super) set_timer: unsafe fn(u64) -> Result<(), isize>,
    pub(super) send: unsafe fn(usize) -> Result<(), isize>,
}

#[cfg(limen_firmware = "sbi")]
impl Call {
    pub const fn new<T: Transport>() -> Self {
        Self {
            extensions: T::extensions,
            services: T::services,
            write_byte: T::write_byte,
            reset: T::reset,
            state: T::state,
            start: T::start,
            stop: T::stop,
            set_timer: T::set_timer,
            send: T::send,
        }
    }
}
