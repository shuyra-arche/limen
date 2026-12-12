//! Verify an installed Lower retains the exclusive local control on rejection.
use super::{TableId, TableMaterial, TableStore, Usage};

impl<M: TableMaterial> Usage<'_, '_, M> {
    pub fn verify_boot_refuses_owned_successor(&self, target: &'static TableStore<M>, id: TableId) {
        let local = self.scope.local().unwrap();
        let active = local.confirmed().expect("actual confirmed owned Lower");
        let physical = target.material(id).unwrap().1.start();
        assert_ne!(active.root(), Some(physical));
        local.control.verify_boot_lower_scope(physical,target.format);
        assert_eq!(local.confirmed(), Some(active));
        assert!(local.control.pending().is_none());
    }
}
