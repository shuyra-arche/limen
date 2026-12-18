//! The publishing directory owns typed custody until the prepaid return
//! position has accepted it. Old direct Pend branches retain only the authorization Root.
use super::Error;
use super::{CageLocator, CageOwner};
use crate::basis::pend::{PendPool, RecordCursor, RecordDiscovery, RootRef, Sweep};
use crate::utils::identity::treaty::Location;

mod custody;
mod publication;
mod retirement;

pub(crate) use custody::ObjectKey;
pub use custody::ObjectSlot;
use custody::ReturnCustody;
pub(in crate::basis) use publication::{IssueSeal, Issuer, PublicationSeal};

const OBJECTS: usize = 3;

// The original slot owns a permanent authorization root. A typed receipt
// and a type-erased directory entry can both recover it from that slot.
type Entry = Location<dyn ReturnCustody + Sync>;

/// Directory entries and their own round-robin retirement position.
pub(super) struct Objects {
    entries: [Option<Entry>; OBJECTS],
    next: usize,
}

impl Objects {
    pub(super) const EMPTY: Self = Self {
        entries: [None; OBJECTS],
        next: 0,
    };

    pub(super) fn is_empty(&self) -> bool {
        self.entries.iter().all(Option::is_none)
    }

    fn next(&mut self) -> Option<Entry> {
        let index = (0..OBJECTS)
            .map(|n| (self.next + n) % OBJECTS)
            .find(|&n| self.entries[n].is_some())?;
        self.next = (index + 1) % OBJECTS;
        self.entries[index]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectProgress {
    Pending,
    AwaitUse(Sweep),
    Detached,
}

/// Management qualification for precisely one publication in the original directory.
pub struct Published<T: 'static> {
    home: CageLocator,
    position: Location<ObjectSlot<T>>,
}

/// The original supplier can recover a handoff after the publisher disappears.
/// The qualification stays bound to this exact RootRef across slot reuse.
pub struct ReturnedObject<T: 'static> {
    position: Location<ObjectSlot<T>>,
}

/// A freshly constructed private Cage. Its sole owner must choose between
/// keeping private management and moving it into an open directory.
#[must_use]
pub struct PrivateCage(pub(super) CageOwner);

impl PrivateCage {
    pub fn id(&self) -> super::CageId {
        self.0.reference().id()
    }
    pub fn into_owner(self) -> CageOwner {
        self.0
    }
}

/// A publication position borrowed from the real private owner or the manager
/// of its currently resident object. A CageLocator alone cannot publish objects.
#[derive(Clone, Copy)]
pub struct Directory<'owner> {
    home: CageLocator,
    authority: Option<&'owner Location<ObjectSlot<CageOwner>>>,
}

/// Original authority retained by a staged constructor until it rechecks the directory.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(in crate::basis) struct DirectoryAppointment {
    home: CageLocator,
    authority: Option<Location<ObjectSlot<CageOwner>>>,
}

impl<T> Published<T> {
    pub(crate) fn owned_by(&self, owner: &CageOwner) -> bool {
        self.home == owner.reference()
    }

    pub(in crate::basis) fn origin(&self) -> RootRef {
        self.position.origin()
    }

    /// Discover only roots belonging to this exact publishing Origin.
    /// This is a retirement observation, not distribution authority.
    pub fn discover_root<P: Copy + Send + Sync>(
        &self,
        supply: &'static PendPool<P>,
        cursor: &mut RecordCursor,
        budget: usize,
    ) -> Result<RecordDiscovery<P>, Error> {
        Ok(supply.discover_root(self.origin(), cursor, budget)?)
    }
}
