//! Distinguish the original Boot predecessor from a live owned predecessor.
use super::{Peer, SwitchError, TableMaterial, Usage};

impl Peer {
    /// # Safety
    /// Retain both roots and the local control even if verification fails.
    pub unsafe fn verify_owned_is_not_boot<M: TableMaterial>(
        &self,
        original: &mut Usage<'_, '_, M>,
    ) {
        let local = original.scope.local_mut().unwrap();
        let before = local.confirmed().unwrap();
        assert!(matches!(unsafe { self.bind(&mut *local.control) }, Err(SwitchError::Scope)));
        assert_eq!(local.confirmed(), Some(before));
        assert!(local.control.pending().is_none());
    }
}
