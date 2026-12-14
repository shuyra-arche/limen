//! A second Image provider that checks the native write on its original hart.
//! The ordinary peer-switch consumer still checks mappings and retirement.
use core::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use metal::{
    memory::mmu::{
        internal::{
            InternalFormat,
            control::{Admission, Domain, LocalTranslation},
            riscv64::{
                context::{Context, Satp},
                format::Format,
            },
        },
        native::Maintenance,
        riscv64::{BootControls, BootHandoff, SupervisorTranslation},
        treaty::SwitchError,
    },
    model::PhysicalAddress,
};
use metal_platform::qemu::riscv64::MmuRegisters as Native;

pub struct Observed;
static INSTALLS: AtomicUsize = AtomicUsize::new(0);
static READS: AtomicUsize = AtomicUsize::new(0);
static ENCODED: AtomicUsize = AtomicUsize::new(0);
static DECODED: AtomicUsize = AtomicUsize::new(0);
static TREES: AtomicUsize = AtomicUsize::new(0);
static FETCHES: AtomicUsize = AtomicUsize::new(0);

pub fn verify() {
    let writes = INSTALLS.load(Relaxed);
    assert!(writes > 0);
    assert!(READS.load(Relaxed) >= writes);
    assert!(TREES.load(Relaxed) > 0);
    assert!(FETCHES.load(Relaxed) > 0);

    // Exercise each selected SATP operation after the peer has withdrawn.
    // This is an encoding sample only. No mapping or root is installed.
    let root = PhysicalAddress::new(0x2000);
    let encoded = ENCODED.load(Relaxed);
    let context = Context::paged(Format::Sv39, root).unwrap();
    assert!(ENCODED.load(Relaxed) > encoded);
    let decoded = DECODED.load(Relaxed);
    assert_eq!(Context::from_bits(context.bits()), Some(context));
    assert!(DECODED.load(Relaxed) > decoded);
    let decoded = DECODED.load(Relaxed);
    assert_eq!(context.mode(), Some(Format::Sv39));
    assert!(DECODED.load(Relaxed) > decoded);
    let decoded = DECODED.load(Relaxed);
    assert_eq!(context.root(), Some(root));
    assert!(DECODED.load(Relaxed) > decoded);
}

// Delegate the exact admitted ASID-zero profile and all native effects.
// Count completions only after returning from the real provider.
unsafe impl Maintenance for Observed {
    unsafe fn order_table() {
        unsafe { Native::order_table() }
    }
    unsafe fn synchronize_leaf(address: u64) {
        unsafe { Native::synchronize_leaf(address) }
    }
    unsafe fn synchronize_tree() {
        unsafe { Native::synchronize_tree() };
        TREES.fetch_add(1, Relaxed);
    }
    unsafe fn synchronize_instructions() {
        unsafe { Native::synchronize_instructions() };
        FETCHES.fetch_add(1, Relaxed);
    }
}
unsafe impl LocalTranslation for Observed {
    unsafe fn admit(hart: usize, request: Admission) -> Result<(Domain, Context), SwitchError> {
        // Delegation must still observe the live SATP through this Image.
        let before = READS.load(Relaxed);
        let admitted = unsafe { Native::admit(hart, request) }?;
        assert!(READS.load(Relaxed) > before);
        Ok(admitted)
    }
    fn check(hart: usize) -> Result<(), SwitchError> {
        Native::check(hart)
    }
    unsafe fn observe() -> Result<Context, SwitchError> {
        let value = unsafe { Native::observe() }?;
        READS.fetch_add(1, Relaxed);
        Ok(value)
    }
    fn physical_root(domain: &Domain, context: Context) -> Option<PhysicalAddress> {
        Native::physical_root(domain, context)
    }
    fn supports(domain: &Domain, previous: Context, context: Context) -> bool {
        Native::supports(domain, previous, context)
    }
    fn prepare(domain: &Domain, previous: Context, context: Context) -> Option<Context> {
        Native::prepare(domain, previous, context)
    }
    fn prepare_table(
        domain: &Domain,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        Native::prepare_table(domain, previous, table, root)
    }
    fn prepare_successor(
        domain: &Domain,
        previous: Context,
        table: InternalFormat,
        root: PhysicalAddress,
    ) -> Option<Context> {
        Native::prepare_successor(domain, previous, table, root)
    }
    fn boot_predecessor(domain: &Domain) -> Option<Context> {
        Native::boot_predecessor(domain)
    }
    fn release_boot(domain: &mut Domain) -> Option<Context> {
        Native::release_boot(domain)
    }
    unsafe fn install(scope: &Domain, next: Context) {
        unsafe { Native::install(scope, next) };
        // An extra observation cannot stand in for the consumer's own readback.
        assert_eq!(unsafe { Native::observe() }, Ok(next));
        INSTALLS.fetch_add(1, Relaxed);
    }
}
unsafe impl Satp for Observed {
    fn encode(mode: Format, root: PhysicalAddress) -> Option<u64> {
        let bits = Native::encode(mode, root)?;
        ENCODED.fetch_add(1, Relaxed);
        Some(bits)
    }
    fn decode(bits: u64) -> Option<(Format, PhysicalAddress)> {
        let fields = Native::decode(bits)?;
        DECODED.fetch_add(1, Relaxed);
        Some(fields)
    }
}
unsafe impl SupervisorTranslation for Observed {
    unsafe fn boot_controls() -> BootControls {
        unsafe { Native::boot_controls() }
    }
    unsafe fn read_user_word(address: usize) -> u64 {
        unsafe { Native::read_user_word(address) }
    }
    unsafe fn write_user_word(address: usize, value: u64) {
        unsafe { Native::write_user_word(address, value) }
    }
    unsafe fn enter(handoff: BootHandoff) {
        unsafe { Native::enter(handoff) }
    }
}
