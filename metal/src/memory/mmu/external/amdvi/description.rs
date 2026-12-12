//! Original AMD-Vi extended feature register and admitted command capability.

/// The supplied extended feature word of this physical controller.
/// This value does not grant access or establish command completion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Description {
    features: u64,
}

impl Description {
    pub const fn describe(features: u64) -> Self {
        Self { features }
    }

    pub const fn source(self) -> u64 {
        self.features
    }

    /// IASup is required by the existing INVALIDATE_ALL command path.
    pub const fn invalidate_all(self) -> bool {
        self.features & (1 << 6) != 0
    }
}
