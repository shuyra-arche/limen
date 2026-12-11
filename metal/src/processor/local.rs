//! The original resident local storage and its native registers.

use core::{cell::UnsafeCell, mem::offset_of};

/// The native processor registers supplied by the Image at link time.
///
/// # Safety
/// Preserve the original address, stack and boot identity of the executing
/// processor. Access the local register with the ordering required by the
/// native ordinary and terminal entries.
pub unsafe trait Registers {
    /// # Safety
    /// Run at a machine entry that may read this native local register.
    unsafe fn address() -> usize;

    /// # Safety
    /// Only the trusted entering processor may publish the exposed address
    /// of its permanent local storage, or clear the inherited register.
    unsafe fn install(address: usize);

    fn stack_pointer() -> usize;

    /// # Safety
    /// The image's entry permits reading the processor's native identity.
    unsafe fn firmware_identity() -> Option<usize>;
}

/// Immutable entry operations chosen by one linked Image. They are available
/// before local storage, ordinary interrupts, or firmware services are ready.
pub struct RegisterSet {
    address: unsafe fn() -> usize,
    install: unsafe fn(usize),
    stack_pointer: fn() -> usize,
    firmware_identity: unsafe fn() -> Option<usize>,
}

impl RegisterSet {
    pub const fn new<R: Registers>() -> Self {
        Self {
            address: R::address,
            install: R::install,
            stack_pointer: R::stack_pointer,
            firmware_identity: R::firmware_identity,
        }
    }

    /// # Safety
    /// The current entry may read the selected native register.
    pub unsafe fn address(&self) -> usize {
        unsafe { (self.address)() }
    }

    /// # Safety
    /// The entering processor owns publication of the original exposed address.
    pub unsafe fn install(&self, address: usize) {
        unsafe { (self.install)(address) };
    }

    pub fn stack_pointer(&self) -> usize {
        (self.stack_pointer)()
    }

    /// # Safety
    /// The current entry may read the selected native processor identity.
    pub unsafe fn firmware_identity(&self) -> Option<usize> {
        unsafe { (self.firmware_identity)() }
    }
}

/// One reserved native extension-window word at the resident address.
#[repr(transparent)]
pub struct ExtensionWindow {
    active: UnsafeCell<usize>,
}

impl ExtensionWindow {
    pub const EXTENSION_WINDOW: usize = offset_of!(Self, active);

    pub const fn new() -> Self {
        Self {
            active: UnsafeCell::new(0),
        }
    }

    /// # Safety
    /// Only the owning ordinary processor may read the installed prefix.
    pub unsafe fn integer(&self) -> bool {
        unsafe { self.active.get().read() == 0 }
    }
}

impl Default for ExtensionWindow {
    fn default() -> Self {
        Self::new()
    }
}

/// Locates the permanent native storage of the current processor.
///
/// # Safety
/// The returned address must be zero or the exposed address of the exact
/// live Storage supplied for this processor, with the original provenance.
/// No other processor's storage or arbitrary inherited address may be
/// returned. A migrated continuation must observe its current location.
pub unsafe trait LocalAddress {
    type Storage: 'static;

    fn address() -> usize;
}

/// The native machine operations used by trusted startup.
///
/// # Safety
/// Installation must address the original resident storage on the executing
/// processor. Stack observation must read its actual active stack pointer.
/// Both operations obey the admitted execution profile.
pub unsafe trait LocalRegisters: LocalAddress {
    /// # Safety
    /// Only trusted entry may install the fresh, exclusive permanent storage,
    /// before ordinary access, interrupts or continuation transfer.
    unsafe fn install(storage: &'static Self::Storage);

    fn stack_pointer() -> usize;
}
