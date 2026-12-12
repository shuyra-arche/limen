//! User calls under the Limen 0x8004 ABI.
//!
//! Each client coordinates one Route. The caller must supply its actual next
//! sequence and exclude other publishers for that Route. After an uncertain
//! return, keep the client and recover on its original Receipt.
//!
//! Select the route supplied by the loader, then verify it through the
//! current binding. A successful open consumes one InspectRoute sequence.
//! Retry an uncertain open on this same client. A Request error carrying
//! Unpublished permits a fresh attempt with the same sequence. For uncertain
//! transport or malformed replies, use Recall. Only Error::Unpublished on
//! Recall releases that attempt. Process a complete terminal result before
//! Forget. After starting Forget retry only Forget until closure is confirmed.
//! An inspection refusal is reported after closing its own sequence. Retry
//! open to check the route again. WrongRoute denotes an actual mismatch.
//!
//! ```
//! use core::num::NonZeroU64;
//! use limen_client::{Error, transport::Transport, units::execution::Execution};
//! use limen_treaty::start::Start;
//!
//! fn execution<T: Transport>(start: &Start<'_>, slot: usize, transport: T)
//!     -> Result<Execution<T>, Error>
//! {
//!     let route = start.routes().nth(slot).ok_or(Error::WrongRoute)?;
//!     // This loader supplies a fresh route with no previous requests.
//!     Ok(Execution::new(transport, route, NonZeroU64::MIN))
//! }
//! ```

#![no_std]

mod call;
mod pair;
mod result;
pub mod transport;
pub mod units;

pub use call::{Client, Operation};
pub use pair::{Mode, Observer};
pub use result::{Decision, Error, Reply};
