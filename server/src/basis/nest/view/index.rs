//! One generation namespace and one pair of endpoint links per retained view.
use super::{Error, MemoId, View, ViewId};
use crate::{
    basis::{
        nest::{DeckId, NestId, State},
        pend::{Registration, UseTarget},
    },
    utils::identity::treaty::{Entry, GenerationTable, Key, ReserveError},
};

use crate::utils::index::list::Neighbours;

pub(super) struct ViewRecord {
    pub(super) view: View,
    memo: Neighbours<Key<()>>,
    deck: Neighbours<Key<()>>,
}

impl ViewRecord {
    pub(super) fn next(&self, index: &ViewIndex) -> Option<ViewId> {
        index.follow(self.memo.next)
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
    pub(in crate::basis::nest) fn slice(&self, key: Key<()>) -> crate::basis::cell::Slice {
        let view = &self.by_key(key).expect("retained View").view;
        crate::basis::cell::Slice {
            cell: view.current.access.id().cell(),
            bytes: view.bytes,
        }
    }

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
        if memo.nest() != deck.nest() {
            return Err(Error::Scope);
        }
        let position = self.records.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(ViewId {
            memo,
            deck: deck.directory_position(),
            position,
        })
    }

    pub(super) fn members(&self, head: Option<Key<()>>) -> impl Iterator<Item = &ViewRecord> {
        let mut cursor = head;
        core::iter::from_fn(move || {
            let record = self.by_key(cursor?).expect("retained Memo member");
            cursor = record.memo.next;
            Some(record)
        })
    }

    pub(in crate::basis::nest) fn follow(&self, key: Option<Key<()>>) -> Option<ViewId> {
        key.map(|key| self.by_key(key).expect("retained View link").view.id)
    }

    fn by_key(&self, key: Key<()>) -> Option<&ViewRecord> {
        self.records.get(key)
    }
    pub(super) fn original(&self, id: ViewId) -> Result<&ViewRecord, Error> {
        self.by_key(id.position)
            .filter(|r| r.view.id == id)
            .ok_or(Error::Gone)
    }
    pub(super) fn original_mut(&mut self, id: ViewId) -> Result<&mut ViewRecord, Error> {
        self.records
            .get_mut(id.position)
            .filter(|r| r.view.id == id)
            .ok_or(Error::Gone)
    }
    fn publish(&mut self, record: ViewRecord) {
        let key = record.view.id.position;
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

    fn memo_links(bank: &mut Bank, id: Key<()>) -> &mut Neighbours<Key<()>> {
        &mut bank.get_mut(id).expect("retained Memo member").memo
    }

    fn deck_links(bank: &mut Bank, id: Key<()>) -> &mut Neighbours<Key<()>> {
        &mut bank.get_mut(id).expect("retained Deck member").deck
    }
}

impl State {
    pub(crate) fn view_grants(&self, id: ViewId) -> Result<[Option<Registration>; 4], Error> {
        Ok(self.view_index.original(id)?.view.grants())
    }

    pub(crate) fn view_target(&self, nest: NestId, target: UseTarget) -> Option<ViewId> {
        let key = nest.use_identity::<ViewId>(target)?;
        let id = self
            .view_index
            .by_key(Key::new((), key.slot(), key.generation()))?
            .view
            .id;
        (id.memo().nest() == nest).then_some(id)
    }
    pub(crate) fn at_endpoints(&self, memo: MemoId, deck: DeckId) -> Result<Option<ViewId>, Error> {
        let head = self.address.memos.original(memo)?.views.head();
        Ok(self
            .view_index
            .members(head)
            .map(|r| r.view.id)
            .find(|id| id.deck() == deck))
    }
    pub(in crate::basis::nest) fn link_view_record(&mut self, view: View) {
        let id = view.id;
        let previous = self
            .address
            .memos
            .original_mut(id.memo())
            .expect("retained address")
            .views
            .insert_after_head(id.position);
        let next = previous.and_then(|head| {
            self.view_index
                .by_key(head)
                .expect("original head")
                .memo
                .next
        });
        let deck_next = self
            .deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .prepend(id.position);
        let bank = &mut self.view_index.records;
        let memo = Neighbours::insert(bank, id.position, previous, next, ViewIndex::memo_links);
        let deck = Neighbours::insert(bank, id.position, None, deck_next, ViewIndex::deck_links);
        self.view_index.publish(ViewRecord { view, memo, deck });
    }

    pub(crate) fn unlink_view(&mut self, id: ViewId) {
        let record = self.view_index.original(id).expect("settled View");
        let (memo, deck) = (record.memo, record.deck);
        let bank = &mut self.view_index.records;
        memo.unlink(bank, id.position, ViewIndex::memo_links);
        deck.unlink(bank, id.position, ViewIndex::deck_links);
        self.address
            .memos
            .original_mut(id.memo())
            .expect("retained Memo")
            .settle_view(id.position, memo.next);
        self.deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .unlink(id.position, deck.next);
        self.view_index.reclaim(id);
    }
    pub(crate) fn next_deck_view_link(&self, id: ViewId) -> Result<Option<ViewId>, Error> {
        Ok(self
            .view_index
            .follow(self.view_index.original(id)?.deck.next))
    }
}
