//! Exact namespace lifetime and its original close cursor.

use super::{Error, Generation};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Lifecycle {
    Vacant(Option<Generation>),
    Preparing(Generation),
    Living(Generation),
    Retiring {
        generation: Generation,
        cursor: usize,
    },
}

impl Lifecycle {
    pub(super) fn prepare(&mut self) -> Result<Generation, Error> {
        let Self::Vacant(previous) = *self else {
            return Err(Error::Installed);
        };
        let generation = Generation::next(previous).ok_or(Error::IdentityExhausted)?;
        *self = Self::Preparing(generation);
        Ok(generation)
    }

    pub(super) fn instance(self) -> Option<Generation> {
        match self {
            Self::Preparing(generation)
            | Self::Living(generation)
            | Self::Retiring { generation, .. } => Some(generation),
            Self::Vacant(_) => None,
        }
    }

    pub(super) fn live(self) -> Option<Generation> {
        match self {
            Self::Living(generation) | Self::Retiring { generation, .. } => Some(generation),
            _ => None,
        }
    }

    pub(super) fn check_open(self) -> Result<(), Error> {
        match self {
            Self::Living(_) => Ok(()),
            Self::Retiring { .. } => Err(Error::Shutting),
            _ => Err(Error::Gone),
        }
    }

    pub(super) fn publish(&mut self, generation: Generation) {
        assert_eq!(*self, Self::Preparing(generation));
        *self = Self::Living(generation);
    }

    pub(super) fn cancel(&mut self, generation: Generation) {
        assert_eq!(*self, Self::Preparing(generation));
        *self = Self::Vacant(Some(generation));
    }

    pub(super) fn shut(&mut self) {
        match *self {
            Self::Living(generation) => {
                *self = Self::Retiring {
                    generation,
                    cursor: 0,
                };
            }
            Self::Retiring { .. } => {}
            _ => unreachable!("original live Cage"),
        }
    }

    pub(super) fn closing(self) -> Option<Generation> {
        match self {
            Self::Retiring { generation, .. } => Some(generation),
            _ => None,
        }
    }

    pub(super) fn cursor(self) -> Result<usize, Error> {
        match self {
            Self::Retiring { cursor, .. } => Ok(cursor),
            _ => Err(Error::NotShutting),
        }
    }

    pub(super) fn advance(&mut self) {
        let Self::Retiring { cursor, .. } = self else {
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
