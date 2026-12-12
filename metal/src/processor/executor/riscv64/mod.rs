pub(crate) mod entry;
pub(in crate::processor) mod local;
pub(crate) use local::current_delivery;
pub(super) mod minor;
pub use minor::configure;
