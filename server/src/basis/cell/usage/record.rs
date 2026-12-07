//! Exact ordinary, table and maintenance Cell access records.
use super::super::{ByteRange, CellId, Error, Key, Rights, Use, UseReceiver, fmt, pend, ptr};
use super::CellPermit;
use crate::basis::pend::HoldingAccess;

/// Identifies one registered use in an exact Cell instance, not a permit
/// or the identity of the owner that consumes the use.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct UseId(pub(in crate::basis::cell) Key<CellId>);

impl UseId {
    pub(crate) fn consumer<T: 'static>(self) -> AccessConsumer {
        let cell = self.0.scope();
        AccessConsumer(pend::UseTarget::new::<T>(
            cell.slot,
            cell.generation,
            self.0.slot(),
            self.0.generation(),
        ))
    }
}

/// Exact generational location of the original consumer's accepted effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessConsumer(pub(crate) pend::UseTarget);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::basis::cell) enum AccessPhase {
    Prepared,
    Accepted,
}

#[derive(Clone, Copy)]
pub(in crate::basis::cell) enum AccessState {
    Prepared {
        receiver: &'static UseReceiver,
        source: HoldingAccess<CellPermit>,
    },
    Accepted(AccessConsumer),
}

#[derive(Debug)]
pub(in crate::basis::cell) struct UseRecord<S = AccessState> {
    pub(in crate::basis::cell) id: UseId,
    pub(in crate::basis::cell) range: ByteRange,
    pub(in crate::basis::cell) rights: Rights,
    pub(in crate::basis::cell) state: S,
}

impl fmt::Debug for AccessState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Prepared { receiver, source } => formatter
                .debug_tuple("Prepared")
                .field(&ptr::from_ref(receiver))
                .field(&source.pend_id())
                .finish(),
            Self::Accepted(consumer) => formatter.debug_tuple("Accepted").field(&consumer).finish(),
        }
    }
}

impl<S> UseRecord<S> {
    pub(in crate::basis::cell) fn prepare(
        id: UseId,
        range: ByteRange,
        rights: Rights,
        state: S,
    ) -> (Self, Use) {
        (
            Self {
                id,
                range,
                rights,
                state,
            },
            Use { id },
        )
    }

    pub(in crate::basis::cell) fn check(&self, access: &Use) -> Result<(), Error> {
        if access.id != self.id {
            return Err(Error::Scope);
        }
        Ok(())
    }
}

impl UseRecord {
    pub(super) fn narrow(&mut self) -> Result<(), Error> {
        if !matches!(self.rights, Rights::READ_WRITE | Rights::READ_EXECUTE) {
            return Err(Error::Access);
        }
        self.rights = Rights::READ;
        Ok(())
    }

    pub(in crate::basis::cell) fn check_consumer(
        &self,
        access: &Use,
        consumer: AccessConsumer,
    ) -> Result<(), Error> {
        self.check(access)?;
        match self.state {
            AccessState::Accepted(original) if original == consumer => Ok(()),
            AccessState::Accepted(_) => Err(Error::Scope),
            _ => Err(Error::Access),
        }
    }

    pub(in crate::basis::cell) fn accept_ordinary(
        &mut self,
        access: &Use,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
        consumer: AccessConsumer,
    ) -> Result<(), Error> {
        self.check_prepared_ordinary(access, receiver, source, range, rights)?;
        self.state = AccessState::Accepted(consumer);
        Ok(())
    }

    pub(in crate::basis::cell) fn check_prepared_ordinary(
        &self,
        access: &Use,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        self.check(access)?;
        let AccessState::Prepared {
            receiver: original_receiver,
            source: original_source,
        } = self.state
        else {
            return Err(Error::Access);
        };
        if !ptr::eq(receiver, original_receiver)
            || source != original_source
            || self.range != range
            || self.rights != rights
        {
            return Err(Error::Scope);
        }
        Ok(())
    }
}
