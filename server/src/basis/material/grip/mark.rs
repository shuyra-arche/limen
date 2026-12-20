//! Terms and current endpoint of a general Cell access.
use super::{Consumer, Palm};
use crate::basis::material::{ByteRange, CellPermit, Error, Rights, fmt, ptr};
use crate::basis::pend::HoldingAccess;

#[derive(Clone, Copy)]
pub(super) enum Owner {
    Palm {
        receiver: &'static Palm,
        source: HoldingAccess<CellPermit>,
    },
    Consumer(Consumer),
}

impl fmt::Debug for Owner {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Palm { receiver, source } => formatter
                .debug_tuple("Palm")
                .field(&ptr::from_ref(receiver))
                .field(&source.pend_id())
                .finish(),
            Self::Consumer(consumer) => formatter.debug_tuple("Consumer").field(&consumer).finish(),
        }
    }
}

/// Its identity comes from the enclosing Cell and the original table entry.
#[derive(Debug)]
pub struct Mark {
    pub(super) range: ByteRange,
    pub(super) rights: Rights,
    pub(super) owner: Owner,
}

impl Mark {
    pub(super) fn narrow(&mut self) -> Result<(), Error> {
        if !matches!(self.rights, Rights::READ_WRITE | Rights::READ_EXECUTE) {
            return Err(Error::Access);
        }
        self.rights = Rights::READ;
        Ok(())
    }

    pub(super) fn check_consumer(&self, consumer: Consumer) -> Result<(), Error> {
        match self.owner {
            Owner::Consumer(original) if original == consumer => Ok(()),
            Owner::Consumer(_) => Err(Error::Scope),
            _ => Err(Error::Access),
        }
    }

    pub(super) fn adopt(
        &mut self,
        receiver: &Palm,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
        consumer: Consumer,
    ) -> Result<(), Error> {
        self.check_palm(receiver, source, range, rights)?;
        self.owner = Owner::Consumer(consumer);
        Ok(())
    }

    pub(super) fn check_palm(
        &self,
        receiver: &Palm,
        source: HoldingAccess<CellPermit>,
        range: ByteRange,
        rights: Rights,
    ) -> Result<(), Error> {
        let Owner::Palm {
            receiver: original_receiver,
            source: original_source,
        } = self.owner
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
