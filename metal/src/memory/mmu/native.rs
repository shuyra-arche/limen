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
