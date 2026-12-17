//! One generation namespace and one pair of endpoint links per retained view.
use super::{Error, MemoId, View, ViewId};
use crate::{
    basis::{
        nest::{DeckId, NestId, State},
        pend::{Registration, UseTarget},
    },
    utils::identity::treaty::{Entry, GenerationTable, Key, ReserveError},
};

/// Each endpoint owns a head and a length projection of the same View bank.
/// The first retained Memo member is stable, whereas Deck links prepend.
pub(in crate::basis::nest) struct Members<Id> {
    head: Option<Id>,
    len: usize,
}

impl<Id: Copy + Eq> Members<Id> {
    pub(in crate::basis::nest) fn new() -> Self {
        Self { head: None, len: 0 }
    }

    pub(in crate::basis::nest) fn head(&self) -> Option<Id> {
        self.head
    }

    pub(in crate::basis::nest) fn len(&self) -> usize {
        self.len
    }

    pub(in crate::basis::nest) fn prepend(&mut self, id: Id) -> Option<Id> {
        self.len += 1;
        self.head.replace(id)
    }

    pub(in crate::basis::nest) fn insert_after_head(&mut self, id: Id) -> Option<Id> {
        self.len += 1;
        let head = self.head;
        self.head.get_or_insert(id);
        head
    }

    pub(in crate::basis::nest) fn unlink(&mut self, id: Id, next: Option<Id>) {
        if self.head == Some(id) {
            self.head = next;
        }
        self.len = self.len.checked_sub(1).expect("retained member");
        debug_assert_eq!(self.head.is_none(), self.len == 0);
    }
}

// Links never escape this bank. Only the exact position and generation
// are needed to repair an adjacent record under the same Nest Turn.
#[derive(Clone, Copy)]
struct Links {
    previous: Option<Key<()>>,
    next: Option<Key<()>>,
}

pub(super) struct ViewRecord {
    pub(super) view: View,
    memo: Links,
    deck: Links,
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
    pub(in crate::basis::nest) fn slice(&self, id: ViewId) -> crate::basis::cell::Slice {
        let view = &self.original(id).expect("retained View").view;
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

    pub(super) fn members(&self, head: Option<ViewId>) -> impl Iterator<Item = &ViewRecord> {
        let mut cursor = head.map(|id| id.position);
        core::iter::from_fn(move || {
            let record = self.by_key(cursor?).expect("retained Memo member");
            cursor = record.memo.next;
            Some(record)
        })
    }

    fn follow(&self, key: Option<Key<()>>) -> Option<ViewId> {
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

    fn unlink(
        &mut self,
        id: ViewId,
        links: Links,
        select: impl Fn(&mut ViewRecord) -> &mut Links,
    ) -> Option<ViewId> {
        if let Some(previous) = links.previous {
            let before = select(self.records.get_mut(previous).expect("predecessor"));
            assert!(before.next == Some(id.position), "original forward link");
            before.next = links.next;
        }
        if let Some(next) = links.next {
            let record = self.records.get_mut(next).expect("successor");
            let after = select(record);
            assert!(
                after.previous == Some(id.position),
                "original backward link"
            );
            after.previous = links.previous;
            Some(record.view.id)
        } else {
            None
        }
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
            .insert_after_head(id);
        let next = previous.and_then(|head| {
            self.view_index
                .original(head)
                .expect("original head")
                .memo
                .next
        });
        let deck_next = self
            .deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .prepend(id);
        self.view_index.publish(ViewRecord {
            view,
            memo: Links {
                previous: previous.map(|head| head.position),
                next,
            },
            deck: Links {
                previous: None,
                next: deck_next.map(|next| next.position),
            },
        });
        if let Some(previous) = previous {
            self.view_index
                .original_mut(previous)
                .expect("predecessor")
                .memo
                .next = Some(id.position);
        }
        if let Some(next) = next {
            self.view_index
                .records
                .get_mut(next)
                .expect("successor")
                .memo
                .previous = Some(id.position);
        }
        if let Some(next) = deck_next {
            self.view_index
                .original_mut(next)
                .expect("Deck successor")
                .deck
                .previous = Some(id.position);
        }
    }

    pub(crate) fn unlink_view(&mut self, id: ViewId) {
        let record = self.view_index.original(id).expect("settled View");
        let (memo, deck) = (record.memo, record.deck);
        let memo_next = self.view_index.unlink(id, memo, |r| &mut r.memo);
        let deck_next = self.view_index.unlink(id, deck, |r| &mut r.deck);
        self.address
            .memos
            .original_mut(id.memo())
            .expect("retained Memo")
            .settle_view(id, memo_next);
        self.deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .unlink(id, deck_next);
        self.view_index.reclaim(id);
    }
    pub(crate) fn next_deck_view_link(&self, id: ViewId) -> Result<Option<ViewId>, Error> {
        Ok(self
            .view_index
            .follow(self.view_index.original(id)?.deck.next))
    }
}
