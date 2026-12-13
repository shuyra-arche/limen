//! Original GIC Group 1 CPU interface registers.

#[derive(Clone, Copy)]
pub enum EoiMode {
    Combined,
    Split,
}

/// Registers of the current PE's Group 1 interface.
///
/// # Safety
/// Operations must affect the original interface and preserve the native
/// observation, signal, acknowledgement and completion ordering. The
/// caller retains responsibility for the admitted PE and claim lifetime.
pub unsafe trait Group1Registers {
    /// # Safety
    /// Use a privileged context allowed to read the native status registers.
    unsafe fn status() -> (usize, usize);

    /// # Safety
    /// The current context may read the architectural feature register.
    unsafe fn features() -> u64;

    /// # Safety
    /// The current context may inspect the GIC system register interface.
    unsafe fn mode() -> Option<EoiMode>;

    /// # Safety
    /// The caller holds the current admitted Group 1 interface.
    unsafe fn priorities() -> (u8, u8);

    /// # Safety
    /// The caller holds the prepared signal and qualifies its original route.
    unsafe fn signal(address: u64);

    /// # Safety
    /// The admitted receiver is ready to retain the result of a single read.
    unsafe fn acknowledge() -> u64;

    /// # Safety
    /// The original claim is ready for priority drop on this PE.
    unsafe fn end(id: u32);

    /// # Safety
    /// The original claim is ready for split deactivation on this PE.
    unsafe fn deactivate(id: u32);
}

/// Immutable register operations selected by the Image implementing Group 1.
pub struct Group1Operations {
    pub status: unsafe fn() -> (usize, usize),
    pub features: unsafe fn() -> u64,
    pub mode: unsafe fn() -> Option<EoiMode>,
    pub priorities: unsafe fn() -> (u8, u8),
    pub signal: unsafe fn(u64),
    pub acknowledge: unsafe fn() -> u64,
    pub end: unsafe fn(u32),
    pub deactivate: unsafe fn(u32),
}

impl Group1Operations {
    pub const fn new<R: Group1Registers>() -> Self {
        Self {
            status: R::status,
            features: R::features,
            mode: R::mode,
            priorities: R::priorities,
            signal: R::signal,
            acknowledge: R::acknowledge,
            end: R::end,
            deactivate: R::deactivate,
        }
    }
}

/// Select the GIC Group 1 CPU registers of the linked Image's Platform.
#[cfg(all(limen_handoff = "uefi", target_arch = "aarch64"))]
#[macro_export]
macro_rules! limen_gic_cpu_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_GIC_GROUP1: $crate::interrupt::gic::Group1Operations =
            $crate::interrupt::gic::Group1Operations::new::<$registers>();
    };
}
