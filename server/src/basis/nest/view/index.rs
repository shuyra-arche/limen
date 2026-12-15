//! One generation namespace and one pair of endpoint links per retained view.
use super::{Error, MemoId, View, ViewId};
use crate::{
    basis::{
        nest::{DeckId, NestId, State},
        pend::{RegisteredUse, Registration, UseTarget},
    },
    utils::identity::treaty::{Entry, GenerationTable, Key, ReserveError},
};

pub(super) struct ViewRecord {
    pub(super) id: ViewId,
    pub(super) view: View,
    span: Option<RegisteredUse>,
    previous: Option<ViewId>,
    pub(super) next: Option<ViewId>,
    deck_previous: Option<ViewId>,
    deck_next: Option<ViewId>,
}

impl ViewRecord {
    pub(super) fn grants(&self) -> [Option<Registration>; 4] {
        let view = &self.view;
        [
            view.authorization.as_ref().map(RegisteredUse::locator),
            self.span.as_ref().map(RegisteredUse::locator),
            Some(view.current.access.registration()),
            view.target()
                .and_then(|target| target.replacement())
                .map(|access| access.registration()),
        ]
    }
}

pub struct ViewStorage<const N: usize>([Entry<ViewRecord>; N]);
impl<const N: usize> ViewStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }
}
impl<const N: usize> Default for ViewStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

type Bank = GenerationTable<'static, (), ViewRecord>;

pub(in crate::basis::nest) struct ViewIndex {
    records: Bank,
}

impl ViewIndex {
    pub(in crate::basis::nest) fn new<const N: usize>(
        storage: &'static mut ViewStorage<N>,
    ) -> Result<Self, Error> {
        Ok(Self {
            records: GenerationTable::new((), &mut storage.0).map_err(|_| Error::Capacity)?,
        })
    }

    pub(in crate::basis::nest) fn prepare(
        &self,
        memo: MemoId,
        deck: DeckId,
    ) -> Result<ViewId, Error> {
        let position = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(ViewId {
            memo,
            deck,
            position,
        })
    }

    fn by_key(&self, key: Key<()>) -> Option<&ViewRecord> {
        self.records.get(key)
    }
    pub(super) fn original(&self, id: ViewId) -> Result<&ViewRecord, Error> {
        self.by_key(id.position)
            .filter(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    pub(super) fn original_mut(&mut self, id: ViewId) -> Result<&mut ViewRecord, Error> {
        self.records
            .get_mut(id.position)
            .filter(|r| r.id == id)
            .ok_or(Error::Gone)
    }
    fn publish(&mut self, record: ViewRecord) {
        let key = record.id.position;
        let bank = &mut self.records;
        let position = bank.reserve().expect("preflighted view");
        assert_eq!(key, position.key());
        assert!(bank.publish(position, record).is_ok());
    }
    fn reclaim(&mut self, id: ViewId) {
        let key = id.position;
        let bank = &mut self.records;
        bank.detach(key).expect("original settled view");
        let (duty, _) = bank.reclaim(key).expect("detached view");
        bank.release(duty).expect("original position");
    }
}

impl State {
    pub(crate) fn view_grants(&self, id: ViewId) -> Result<[Option<Registration>; 4], Error> {
        Ok(self.view_index.original(id)?.grants())
    }

    pub(crate) fn view_target(&self, nest: NestId, target: UseTarget) -> Option<ViewId> {
        let key = nest.use_identity::<ViewId>(target)?;
        let id = self
            .view_index
            .by_key(Key::new((), key.slot(), key.generation()))?
            .id;
        (id.mapping().nest() == nest).then_some(id)
    }
    pub(crate) fn at_endpoints(
        &mut self,
        memo: MemoId,
        deck: DeckId,
    ) -> Result<Option<ViewId>, Error> {
        let mut cursor = self.address.memos.original(memo)?.view_head;
        while let Some(id) = cursor {
            if id.context() == deck {
                return Ok(Some(id));
            }
            cursor = self.view_index.original(id)?.next;
        }
        Ok(None)
    }
    pub(crate) fn link_view(&mut self, id: ViewId, view: View, span: Option<RegisteredUse>) {
        self.address
            .memos
            .original(id.mapping())
            .expect("retained Memo")
            .views
            .retain()
            .expect("preflighted additional View");
        self.link_view_record(id, view, span);
    }

    pub(in crate::basis::nest) fn link_first_view(
        &mut self,
        id: ViewId,
        view: View,
        span: Option<RegisteredUse>,
    ) {
        let memo = self.address.memos.original(id.mapping()).expect("new Memo");
        assert_eq!(memo.views.counts(), (1, 1), "new Memo owns its first View");
        assert!(memo.view_head.is_none(), "first View has no predecessor");
        self.link_view_record(id, view, span);
    }

    fn link_view_record(&mut self, id: ViewId, view: View, span: Option<RegisteredUse>) {
        let memo = self
            .address
            .memos
            .original(id.mapping())
            .expect("retained address");
        let previous = memo.view_head;
        let next = if let Some(previous) = previous {
            self.view_index
                .original(previous)
                .expect("original head")
                .next
        } else {
            memo.view_head
        };
        if previous.is_none() {
            memo.view_head = Some(id);
        }
        let deck_next = self.link_deck_view(id);
        self.view_index.publish(ViewRecord {
            id,
            view,
            span,
            previous,
            next,
            deck_previous: None,
            deck_next,
        });
        if let Some(previous) = previous {
            self.view_index
                .original_mut(previous)
                .expect("predecessor")
                .next = Some(id);
        }
        if let Some(next) = next {
            self.view_index
                .original_mut(next)
                .expect("successor")
                .previous = Some(id);
        }
        if let Some(next) = deck_next {
            self.view_index
                .original_mut(next)
                .expect("Deck successor")
                .deck_previous = Some(id);
        }
    }
    pub(crate) fn unlink_view(&mut self, id: ViewId) {
        let record = self.view_index.original(id).expect("settled view");
        let (previous, next, deck_previous, deck_next) = (
            record.previous,
            record.next,
            record.deck_previous,
            record.deck_next,
        );
        let memo = self
            .address
            .memos
            .original(id.mapping())
            .expect("retained address");
        memo.views.settle();
        if memo.view_head == Some(id) {
            memo.view_head = next;
        }
        if let Some(previous) = previous {
            self.view_index
                .original_mut(previous)
                .expect("predecessor")
                .next = next;
        }
        if let Some(next) = next {
            self.view_index
                .original_mut(next)
                .expect("successor")
                .previous = previous;
        }
        if let Some(previous) = deck_previous {
            self.view_index
                .original_mut(previous)
                .expect("Deck predecessor")
                .deck_next = deck_next;
        }
        if let Some(next) = deck_next {
            self.view_index
                .original_mut(next)
                .expect("Deck successor")
                .deck_previous = deck_previous;
        }
        self.unlink_deck_view(id, deck_next);
        self.view_index.reclaim(id);
    }
    pub(crate) fn next_deck_view_link(&self, id: ViewId) -> Result<Option<ViewId>, Error> {
        Ok(self.view_index.original(id)?.deck_next)
    }
}
