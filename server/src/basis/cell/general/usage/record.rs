//! Terms and current endpoint of a general Cell access.
use crate::basis::cell::{
    ByteRange, CellPermit, Error, Rights, UseConsumer, UseReceiver, fmt, ptr,
};
use crate::basis::pend::HoldingAccess;

#[derive(Clone, Copy)]
pub(in crate::basis::cell) enum UseState {
    Issued {
        receiver: &'static UseReceiver,
        source: HoldingAccess<CellPermit>,
    },
    Adopted(UseConsumer),
}

impl fmt::Debug for UseState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Issued { receiver, source } => formatter
                .debug_tuple("Issued")
                .field(&ptr::from_ref(receiver))
                .field(&source.pend_id())
                .finish(),
            Self::Adopted(consumer) => formatter.debug_tuple("Adopted").field(&consumer).finish(),
        }
    }
}

/// Its identity comes from the enclosing Cell and the original table entry.
#[derive(Debug)]
pub(in crate::basis::cell) struct UseRecord {
    pub(super) range: ByteRange,
    pub(super) rights: Rights,
    pub(super) state: UseState,
}

impl UseRecord {
    pub(super) fn narrow(&mut self) -> Result<(), Error> {
        if !matches!(self.rights, Rights::READ_WRITE | Rights::READ_EXECUTE) {
            return Err(Error::Access);
        }
        self.rights = Rights::READ;
        Ok(())
    }

    pub(super) fn check_consumer(&self, consumer: UseConsumer) -> Result<(), Error> {
        match self.state {
            UseState::Adopted(original) if original == consumer => Ok(()),
            UseState::Adopted(_) => Err(Error::Scope),
            _ => Err(Error::Access),
        }
    }

    pub(super) fn adopt(
        &mut self,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
        consumer: UseConsumer,
    ) -> Result<(), Error> {
        self.check_issued(receiver, source, range, rights)?;
        self.state = UseState::Adopted(consumer);
        Ok(())
    }

    pub(super) fn check_issued(
        &self,
        receiver: &UseReceiver,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        let UseState::Issued {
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
