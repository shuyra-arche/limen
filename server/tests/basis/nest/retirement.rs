use super::{ProjectionId, ProjectionRetirement, State};

impl ProjectionRetirement {
    /// Keep this exact pending receipt contended on the peer hart.
    pub fn with_pending_retirement_held(&self, id: ProjectionId, wait: impl FnOnce()) {
        self.0
            .acquire(|state| {
                assert!(matches!(*state, State::Pending(original, _) if original == id));
                wait();
            })
            .unwrap();
    }
}
