//! The ordinary issued/adopted Use state; Table and Care supply their own state.
use crate::basis::cell::{
    ByteRange, CellPermit, Error, Rights, Use, UseConsumer, UseReceiver, UseRecord, fmt, ptr,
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

impl UseRecord<UseState> {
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
        consumer: UseConsumer,
    ) -> Result<(), Error> {
        self.check(access)?;
        match self.state {
            UseState::Adopted(original) if original == consumer => Ok(()),
            UseState::Adopted(_) => Err(Error::Scope),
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
        consumer: UseConsumer,
    ) -> Result<(), Error> {
        self.check_prepared_ordinary(access, receiver, source, range, rights)?;
        self.state = UseState::Adopted(consumer);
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
