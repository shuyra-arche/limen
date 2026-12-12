//! Exact scoped access to a resident User recovery View.

use super::{ViewAdmission, ViewId, ViewPhase};
use limen_treaty::model::{ByteLength, NestAddress};
use {
    crate::{
        basis::{
            cell::Rights,
            nest::{DeckLocator, Error, Placement},
            unit::UnitId,
        },
        utils::sync::treaty::TurnAccess,
    },
    metal::memory::mmu::treaty::Privilege,
};

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) struct BufferPosition {
    id: ViewId,
    revision: u64,
}

impl DeckLocator {
    pub(crate) fn buffer_view(self, address: NestAddress) -> Result<ViewAdmission, Error> {
        let id = self.state().acquire(|state| {
            let memo = state.memo_at(address).ok_or(Error::Scope)?;
            state
                .at_endpoints(memo, self.context())?
                .ok_or(Error::Scope)
        })??;
        self.locator().view_admission(id)
    }
}

impl ViewAdmission {
    /// The callback is limited to a bounded native data access. The Nest,
    /// physical Cell, original recovery source and grant gates remain held.
    pub(crate) fn with_buffer_word<R>(
        &self,
        deck: DeckLocator,
        unit: UnitId,
        held: &mut TurnAccess<'_>,
        address: NestAddress,
        rights: Rights,
        expected: Option<BufferPosition>,
        copy: impl FnOnce() -> R,
    ) -> Result<(BufferPosition, R), Error> {
        let span = address.range(ByteLength::new(8)).ok_or(Error::Scope)?;
        let state = held.access(deck.state()).expect("original Nest");
        let view = state.original_view(self.id)?;
        let Placement::Reserved(reservation) = view.placement else {
            return Err(Error::Scope);
        };
        if self.id.context() != deck.context()
            || !view.range.covers(span)
            || state.recovery_for(reservation)?.privilege(deck.context())? != Privilege::User
        {
            return Err(Error::Scope);
        }
        self.join(deck.locator(), held, self.qualification, |view, _, open| {
            let projection = view.projection;
            let position = BufferPosition {
                id: self.id,
                revision: projection.revision(),
            };
            if !open
                || projection.phase() != ViewPhase::Active
                || !projection.rights().covers(rights)
                || !Rights::READ_WRITE.covers(projection.rights())
                || !projection.current.access.admits_unit(
                    deck.context(),
                    self.qualification.id(),
                    unit,
                )
                || expected.is_some_and(|original| original != position)
            {
                return Err(Error::Scope);
            }
            Ok((position, copy()))
        })
    }
}
