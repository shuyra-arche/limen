pub mod local;

mod protection;
pub use protection::{Native, wait_for_interrupt};
