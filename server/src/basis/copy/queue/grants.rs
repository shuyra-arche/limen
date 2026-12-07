//! Prepaid discovery of external authorization branches, not holding counts.

use super::{Error, Permit};
use crate::{
    basis::pend::{HoldingAccess, WeakGrant},
    metal::identity::treaty::Slot,
};

const INLINE: usize = 4;

type Grant = WeakGrant<Permit>;

enum Position {
    Free(Option<Slot>),
    Tracked(Grant),
}

/// Independent capacity for a queue with more than four root/derived branches.
/// It does not supply Pend records or make a branch retain an external holder.
pub struct QueueGrants<const G: usize>([Position; G]);

impl<const G: usize> QueueGrants<G> {
    pub const fn new() -> Self {
        const {
            assert!(G != 0 && G - 1 <= u32::MAX as usize);
        }
        Self([const { Position::Free(None) }; G])
    }
}

impl<const G: usize> Default for QueueGrants<G> {
    fn default() -> Self {
        Self::new()
    }
}

enum Storage {
    Inline([Position; INLINE]),
    Supplied(&'static mut [Position]),
}

impl Storage {
    fn positions(&self) -> &[Position] {
        match self {
            Self::Inline(positions) => positions,
            Self::Supplied(positions) => positions,
        }
    }

    fn positions_mut(&mut self) -> &mut [Position] {
        match self {
            Self::Inline(positions) => positions,
            Self::Supplied(positions) => positions,
        }
    }
}

/// The exact queue generation qualifies every candidate. Pend identity
/// excludes stale removal even after this local index position is recycled.
#[derive(Clone, Copy)]
pub(super) struct Candidate {
    position: Slot,
    grant: Grant,
}

impl Candidate {
    pub(super) fn retains(self) -> Result<bool, Error> {
        Ok(self.grant.retains()?)
    }
}

pub(super) struct Grants {
    storage: Storage,
    free: Option<Slot>,
    count: usize,
    scan: usize,
}

impl Grants {
    pub(super) const fn inline() -> Self {
        Self::new(Storage::Inline([const { Position::Free(None) }; INLINE]))
    }

    pub(super) const fn supplied<const G: usize>(storage: &'static mut QueueGrants<G>) -> Self {
        Self::new(Storage::Supplied(&mut storage.0))
    }

    const fn new(storage: Storage) -> Self {
        Self {
            storage,
            free: None,
            count: 0,
            scan: 0,
        }
    }

    /// A newly created queue generation has no external branch. An explicit
    /// Delete can retire its old weak index while Pend retains the actual
    /// old branches. Reset only at construction, never on the delivery path.
    pub(super) fn initialize(&mut self) {
        self.free = None;
        self.count = 0;
        self.scan = 0;
        for (index, position) in self.storage.positions_mut().iter_mut().enumerate().rev() {
            *position = Position::Free(self.free);
            self.free = Some(Slot::new(index).expect("representable grant position"));
        }
    }

    pub(super) fn capacity(&self) -> usize {
        self.storage.positions().len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub(super) fn check_capacity(&self) -> Result<(), Error> {
        self.free.map(|_| ()).ok_or(Error::Capacity)
    }

    /// The original issuance and this insertion commit in one queue Turn.
    pub(super) fn track(&mut self, holding: HoldingAccess<Permit>) {
        let slot = self.free.expect("prepaid grant position");
        let position = &mut self.storage.positions_mut()[slot.index()];
        let Position::Free(next) = *position else {
            unreachable!("original free grant");
        };
        self.free = next;
        *position = Position::Tracked(WeakGrant::new(holding));
        self.count += 1;
    }

    /// Examine one slot per budget unit. The cursor advances even when the
    /// slot is empty, the branch remains live or the subsequent probe is busy.
    pub(super) fn candidate(&mut self) -> Option<Candidate> {
        if self.is_empty() {
            return None;
        }
        let index = self.scan;
        self.scan = (index + 1) % self.capacity();
        match self.storage.positions()[index] {
            Position::Tracked(grant) => Some(Candidate {
                position: Slot::new(index).expect("representable grant position"),
                grant,
            }),
            Position::Free(_) => None,
        }
    }

    pub(super) fn remove(&mut self, candidate: Candidate) -> bool {
        let position = &mut self.storage.positions_mut()[candidate.position.index()];
        if !matches!(position, Position::Tracked(grant) if *grant == candidate.grant) {
            return false;
        }
        *position = Position::Free(self.free.replace(candidate.position));
        self.count -= 1;
        true
    }
}
