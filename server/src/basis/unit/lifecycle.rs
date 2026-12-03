//! Logical publication and terminal decisions, independent of machine material.

use super::End;
#[cfg(any(limen_target, test))]
use super::Error;
#[cfg(any(limen_target, test))]
use crate::metal::identity::treaty::Slot;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lifecycle {
    Live,
    Ending,
    Ended(End),
}

#[cfg(any(limen_target, test))]
pub(super) enum State<Binding> {
    Vacant(Option<Slot>),
    Reserved,
    Retired,
    Live(Binding),
    Ending { end: End, binding: Binding },
    Ended(End),
}

#[cfg(any(limen_target, test))]
impl<Binding> State<Binding> {
    pub(super) fn lifecycle(&self) -> Result<Lifecycle, Error> {
        match self {
            Self::Live(_) => Ok(Lifecycle::Live),
            Self::Ending { .. } => Ok(Lifecycle::Ending),
            Self::Ended(end) => Ok(Lifecycle::Ended(*end)),
            Self::Vacant(_) | Self::Reserved | Self::Retired => Err(Error::Gone),
        }
    }

    pub(super) fn begin_end(&mut self, end: End) -> Result<(), Error> {
        match self {
            Self::Live(_) => {}
            Self::Ending { end: accepted, .. } | Self::Ended(accepted) if *accepted == end => {
                return Ok(());
            }
            _ => return Err(Error::NotLive),
        }
        let Self::Live(binding) = core::mem::replace(self, Self::Vacant(None)) else {
            unreachable!()
        };
        *self = Self::Ending { end, binding };
        Ok(())
    }

    /// Called under the record owner's protection after its actual external
    /// obligations have settled. The caller must return the original material
    /// before making the protected End observable.
    pub(super) fn finish_end(&mut self) -> Result<Option<Binding>, Error> {
        let end = match self {
            Self::Ending { end, .. } => *end,
            Self::Ended(_) => return Ok(None),
            _ => return Err(Error::NotEnding),
        };
        let Self::Ending { binding, .. } = core::mem::replace(self, Self::Ended(end)) else {
            unreachable!()
        };
        Ok(Some(binding))
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/unit/lifecycle.rs"]
mod tests;
