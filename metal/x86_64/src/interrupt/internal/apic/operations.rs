//! xAPIC qualifiers and the optional TSC deadline register.

/// Local CPU operations needed by the xAPIC owner.
///
/// # Safety
/// Observe the executing CPU's actual state. Deadline writes must order the
/// original xAPIC LVT memory writes before the non-serializing MSR write.
pub unsafe trait Registers {
    fn matches_madt(processor: usize, madt: metal::description::acpi::Madt<'_>) -> bool;
    fn code_selector() -> u16;
    fn leaf_one() -> Option<[u32; 2]>;
    fn flags() -> usize;

    /// # Safety
    /// Run at ring 0 on a CPU with APIC and MSR support.
    unsafe fn base() -> u64;

    /// # Safety
    /// The caller controls the original local deadline-capable APIC.
    unsafe fn deadline() -> u64;

    /// # Safety
    /// The caller controls the original local APIC and its selected timer LVT.
    unsafe fn set_deadline(count: u64);
}

pub struct RegisterOperations {
    pub code_selector: fn() -> u16,
    pub leaf_one: fn() -> Option<[u32; 2]>,
    pub flags: fn() -> usize,
    pub base: unsafe fn() -> u64,
    pub deadline: unsafe fn() -> u64,
    pub set_deadline: unsafe fn(u64),
}

impl RegisterOperations {
    pub const fn new<R: Registers>() -> Self {
        Self {
            code_selector: R::code_selector,
            leaf_one: R::leaf_one,
            flags: R::flags,
            base: R::base,
            deadline: R::deadline,
            set_deadline: R::set_deadline,
        }
    }
}

/// Select the local xAPIC register operations before firmware handoff.
#[macro_export]
macro_rules! limen_xapic_registers {
    ($registers:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_MADT_PROCESSOR: $crate::interrupt::apic::MadtProcessor =
            <$registers as $crate::interrupt::apic::operations::Registers>::matches_madt;
        #[unsafe(no_mangle)]
        static LIMEN_XAPIC_REGISTERS: $crate::interrupt::apic::RegisterOperations =
            $crate::interrupt::apic::RegisterOperations::new::<$registers>();
    };
}

pub type MadtProcessor = fn(usize, metal::description::acpi::Madt<'_>) -> bool;
