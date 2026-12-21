//! Exact scoped access to a resident User recovery View.

use super::{ViewAdmission, ViewId, ViewPhase};
use limen_treaty::model::{ByteLength, NestAddress};
use {
    crate::{
        basis::{
            mapping::{DeckId, Error},
            material::Rights,
            unit::UnitId,
        },
        utils::sync::treaty::TurnAccess,
    },
    metal::memory::mmu::treaty::Privilege,
};

pub(crate) type BufferPosition = (ViewId, u64);

impl DeckId {
    pub(crate) fn buffer_view(self, address: NestAddress) -> Result<ViewAdmission, Error> {
        let id = self.state().acquire(|state| {
            let memo = state.memo_at(self.nest(), address).ok_or(Error::Scope)?;
            state.at_endpoints(memo, self)?.ok_or(Error::Scope)
        })??;
        self.locator().view_admission(id)
    }
}

impl ViewAdmission {
    /// The callback is limited to a bounded native data access. The Nest,
    /// physical Cell, original recovery source and grant gates remain held.
    pub(crate) fn with_buffer_word<R>(
        &self,
        binding: DeckId,
        unit: UnitId,
        held: &mut TurnAccess<'_>,
        address: NestAddress,
        rights: Rights,
        expected: Option<BufferPosition>,
        copy: impl FnOnce() -> R,
    ) -> Result<(BufferPosition, R), Error> {
        let span = address.range(ByteLength::new(8)).ok_or(Error::Scope)?;
        let state = held.access(binding.state()).expect("original Nest");
        let view = state.original_view(self.id)?;
        let Some(reservation) = view.placement() else {
            return Err(Error::Scope);
        };
        if self.id.deck() != binding
            || !view.range().covers(span)
            || state.source_privilege(reservation, binding)? != Privilege::User
        {
            return Err(Error::Scope);
        }
        self.inspect_open(binding.locator(), held, Error::Scope, |view| {
            let position = (self.id, view.revision());
            if view.phase() != ViewPhase::Active
                || !view.rights().covers(rights)
                || !Rights::READ_WRITE.covers(view.rights())
                || !view
                    .audience
                    .admits_unit(binding, self.qualification().id(), unit)
                || expected.is_some_and(|original| original != position)
            {
                return Err(Error::Scope);
            }
            Ok((position, copy()))
        })
    }
}
