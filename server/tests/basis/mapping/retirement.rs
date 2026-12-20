use super::{State, ViewId, ViewRetirement};

impl ViewRetirement {
    /// Keep this exact pending receipt contended on the peer hart.
    pub fn with_pending_retirement_held(&self, id: ViewId, wait: impl FnOnce()) {
        self.0
            .acquire(|state| {
                assert!(matches!(*state, State::Pending((original, _)) if original == id));
                wait();
            })
            .unwrap();
    }
}
