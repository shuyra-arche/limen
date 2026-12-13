//! Exercise the pure native admission rules without claiming continuity of a rejected root.
use super::{Predecessor as Boot, LocalContext, PhysicalAddress};
use crate::memory::mmu::internal::{InternalFormat,native_installation::NativeInstallation};

impl LocalContext<'_> {
    pub(crate) fn verify_boot_lower_scope(&self, target: PhysicalAddress,format:InternalFormat) {
        let (native, active) = self.confirmed_native().unwrap();
        let Some(Boot::Lower { original, enabled, .. }) = native.boot else {
            panic!("original Boot Lower scope");
        };
        assert_ne!(active.ttbr0, original.ttbr0);
        assert_ne!(target.get(), original.ttbr0);
        assert_eq!(format.profile(),Some(native.profile()));
        // The original boot controls admit the same physical page and format.
        // Only its use as a successor of the newly installed Lower is refused.
        let request = native.prepare_table(original, format, target).unwrap();
        assert_eq!(request.ttbr0, target.get());
        assert_eq!(request.ttbr1, active.ttbr1);
        assert_eq!(request.tcr, enabled);
        assert!(native.prepare(active, target).is_none());
        assert!(native.prepare_table(active, format, target).is_none());
    }
}
