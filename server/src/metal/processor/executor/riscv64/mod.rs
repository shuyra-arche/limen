pub(in crate::metal) mod entry;
pub(in crate::metal::processor) mod local;
pub(in crate::metal) use local::current_delivery;
pub(super) mod minor;
pub use minor::configure;
