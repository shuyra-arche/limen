//! User calls under the Limen 0x8004 ABI.
//!
//! Each client coordinates one Route. The caller must supply its actual next
//! sequence and exclude other publishers for that Route. After an uncertain
//! return, keep the client and recover on its original Receipt.
//!
//! Select the route supplied by the loader, then verify it through the
//! current binding. A successful open consumes one InspectRoute sequence.
//! Retry an uncertain open on this same client. After issuing Submit, use
//! Recall to recover and Forget only after processing the terminal result.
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
