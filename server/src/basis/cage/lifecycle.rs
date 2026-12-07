//! Exact namespace lifetime and its original close cursor.

use super::{Error, Generation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Lifecycle {
    Vacant(Option<Generation>),
    Preparing(Generation),
    Open(Generation),
    Shutting {
        generation: Generation,
        cursor: usize,
    },
}

impl Lifecycle {
    pub(super) fn next(self) -> Result<Generation, Error> {
        match self {
            Self::Vacant(previous) => Generation::next(previous).ok_or(Error::IdentityExhausted),
            _ => Err(Error::Installed),
        }
    }

    pub(super) fn instance(self) -> Option<Generation> {
        match self {
            Self::Preparing(generation)
            | Self::Open(generation)
            | Self::Shutting { generation, .. } => Some(generation),
            Self::Vacant(_) => None,
        }
    }

    pub(super) fn live(self) -> Option<Generation> {
        match self {
            Self::Open(generation) | Self::Shutting { generation, .. } => Some(generation),
            _ => None,
        }
    }

    pub(super) fn check_open(self) -> Result<(), Error> {
        match self {
            Self::Open(_) => Ok(()),
            Self::Shutting { .. } => Err(Error::Shutting),
            _ => Err(Error::Gone),
        }
    }

    pub(super) fn publish(&mut self, generation: Generation) {
        assert_eq!(*self, Self::Preparing(generation));
        *self = Self::Open(generation);
    }

    pub(super) fn cancel(&mut self, generation: Generation) {
        assert_eq!(*self, Self::Preparing(generation));
        *self = Self::Vacant(Some(generation));
    }

    pub(super) fn shut(&mut self) {
        match *self {
            Self::Open(generation) => {
                *self = Self::Shutting {
                    generation,
                    cursor: 0,
                };
            }
            Self::Shutting { .. } => {}
            _ => unreachable!("original live Cage"),
        }
    }

    pub(super) fn closing(self) -> Option<Generation> {
        match self {
            Self::Shutting { generation, .. } => Some(generation),
            _ => None,
        }
    }

    pub(super) fn cursor(self) -> Result<usize, Error> {
        match self {
            Self::Shutting { cursor, .. } => Ok(cursor),
            _ => Err(Error::NotShutting),
        }
    }

    pub(super) fn advance(&mut self) {
        let Self::Shutting { cursor, .. } = self else {
            unreachable!("original closing Cage");
        };
        *cursor += 1;
    }

    pub(super) fn retire(&mut self) {
        let generation = self.closing().expect("original closing Cage");
        *self = Self::Vacant(Some(generation));
    }
}

#[cfg(test)]
#[path = "../../../tests/basis/cage/lifecycle.rs"]
mod tests;
