//! Native translation publication and visibility from the Image.

/// CPU page-table publication and invalidation operations.
///
/// # Safety
/// The implementation must order the original descriptor writes and make
/// stale translation or instruction state inaccessible in the advertised
/// hardware scope. The caller retains the affected tables and native access.
pub unsafe trait Maintenance {
    /// # Safety
    /// Execute only in the admitted table-write scope.
    unsafe fn order_table();
    /// # Safety
    /// Own the affected translation scope and retain its original backing.
    unsafe fn synchronize_tree();
    /// # Safety
    /// Own and retain normal memory entering the admitted instruction scope.
    unsafe fn synchronize_instructions();
    /// # Safety
    /// The address is in the admitted scope and its backing remains retained.
    unsafe fn synchronize_leaf(address: u64);
}

pub struct MaintenanceSet {
    order_table: unsafe fn(),
    synchronize_tree: unsafe fn(),
    synchronize_instructions: unsafe fn(),
    synchronize_leaf: unsafe fn(u64),
}

impl MaintenanceSet {
    pub const fn new<T: Maintenance>() -> Self {
        Self {
            order_table: T::order_table,
            synchronize_tree: T::synchronize_tree,
            synchronize_instructions: T::synchronize_instructions,
            synchronize_leaf: T::synchronize_leaf,
        }
    }

    /// # Safety
    /// Meet the admitted table-write conditions of `Maintenance::order_table`.
    pub unsafe fn order_table(&self) {
        unsafe { (self.order_table)() }
    }

    /// # Safety
    /// Meet the translation conditions of `Maintenance::synchronize_tree`.
    pub unsafe fn synchronize_tree(&self) {
        unsafe { (self.synchronize_tree)() }
    }

    /// # Safety
    /// Meet the memory and execution conditions of `Maintenance::synchronize_instructions`.
    pub unsafe fn synchronize_instructions(&self) {
        unsafe { (self.synchronize_instructions)() }
    }

    /// # Safety
    /// Meet the address conditions of `Maintenance::synchronize_leaf`.
    pub unsafe fn synchronize_leaf(&self, address: u64) {
        unsafe { (self.synchronize_leaf)(address) }
    }
}

/// The original root register on a native processor with a word-sized context.
///
/// # Safety
/// Read the actual register. Preserve the selected native install ordering
/// and all required translation retirement on writes.
pub unsafe trait RootRegister {
    /// # Safety
    /// The current entry permits the original register access.
    unsafe fn read() -> u64;

    /// # Safety
    /// Own the original root register and qualify the successor while
    /// retaining both roots and their mappings across this transition.
    unsafe fn install(next: u64);
}

pub struct RootOperations {
    read: unsafe fn() -> u64,
    install: unsafe fn(u64),
}

impl RootOperations {
    pub const fn new<R: RootRegister>() -> Self {
        Self {
            read: R::read,
            install: R::install,
        }
    }

    /// # Safety
    /// The current entry permits original register access.
    pub unsafe fn read(&self) -> u64 {
        unsafe { (self.read)() }
    }

    /// # Safety
    /// Preserve the original root and access requirements of `RootRegister::install`.
    pub unsafe fn install(&self, next: u64) {
        unsafe { (self.install)(next) }
    }
}
