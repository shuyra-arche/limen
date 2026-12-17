//! The two memberships of a live View. Both endpoints and the View stay
//! published until unlink under the same Nest Turn. Only these private
//! links use bare slots. Every incoming key is checked at all three owners.
use super::{Error, MemoId, View, ViewId};
use crate::{
    basis::{
        nest::{DeckId, NestId, State},
        pend::{Registration, UseTarget},
    },
    utils::{
        identity::treaty::{Entry, GenerationTable, Key, ReserveError, Slot},
        index::list::Neighbours,
    },
};

pub(in crate::basis::nest) type Views = GenerationTable<'static, (), View>;

pub struct ViewStorage<const N: usize>([Entry<View>; N]);
impl<const N: usize> ViewStorage<N> {
    pub const fn new() -> Self {
        Self([const { Entry::EMPTY }; N])
    }

    pub(in crate::basis::nest) fn table(&'static mut self) -> Result<Views, Error> {
        GenerationTable::new((), &mut self.0).map_err(|_| Error::Capacity)
    }
}
impl<const N: usize> Default for ViewStorage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewId {
    pub(in crate::basis::nest) fn prepare(
        views: &Views,
        memo: MemoId,
        deck: DeckId,
    ) -> Result<Self, Error> {
        if memo.nest() != deck.nest() {
            return Err(Error::Scope);
        }
        let position = views.next_key().map_err(|error| match error {
            ReserveError::IdentityExhausted => Error::Exhausted,
            _ => Error::Capacity,
        })?;
        Ok(Self {
            memo,
            deck: deck.directory_position(),
            position,
        })
    }
}

impl View {
    pub(super) fn connects(&self, id: ViewId) -> bool {
        self.memo == id.memo.0.slot() && self.deck == id.deck.slot()
    }

    pub(in crate::basis::nest) fn slice(&self) -> crate::basis::cell::Slice {
        crate::basis::cell::Slice {
            cell: self.current.access.id().cell(),
            bytes: self.bytes,
        }
    }

    fn member(views: &mut Views, at: Slot) -> &mut View {
        let (key, _) = views.published_at(at.index()).expect("retained View");
        views.get_mut(key).expect("original member")
    }

    fn memo_links(views: &mut Views, at: Slot) -> &mut Neighbours<Slot> {
        &mut Self::member(views, at).memo_links
    }

    fn deck_links(views: &mut Views, at: Slot) -> &mut Neighbours<Slot> {
        &mut Self::member(views, at).deck_links
    }
}

impl State {
    fn view_id(&self, position: Key<()>, view: &View) -> ViewId {
        let (memo, _) = self
            .address
            .memos
            .published_at(view.memo.index())
            .expect("retained Memo");
        let deck = self.decks.position(view.deck);
        ViewId {
            memo: MemoId(memo),
            deck,
            position,
        }
    }

    pub(in crate::basis::nest) fn follow_view(&self, link: Option<Slot>) -> Option<ViewId> {
        let (position, view) = self
            .views
            .published_at(link?.index())
            .expect("retained View link");
        Some(self.view_id(position, view))
    }

    pub(super) fn retained_view(&self, id: ViewId) -> Result<&View, Error> {
        self.address.memos.original(id.memo())?;
        self.deck(id.deck())?;
        self.views
            .get(id.position)
            .filter(|view| view.connects(id))
            .ok_or(Error::Gone)
    }

    pub(super) fn memo_views(&self, head: Option<Slot>) -> impl Iterator<Item = (Key<()>, &View)> {
        let mut cursor = head;
        core::iter::from_fn(move || {
            let (key, view) = self
                .views
                .published_at(cursor?.index())
                .expect("retained Memo member");
            cursor = view.memo_links.next;
            Some((key, view))
        })
    }

    pub(crate) fn view_grants(&self, id: ViewId) -> Result<[Option<Registration>; 4], Error> {
        Ok(self.retained_view(id)?.grants())
    }

    pub(crate) fn view_target(&self, nest: NestId, target: UseTarget) -> Option<ViewId> {
        let key = nest.use_identity::<ViewId>(target)?;
        let position = Key::new((), key.slot(), key.generation());
        let id = self.view_id(position, self.views.get(position)?);
        (id.memo().nest() == nest).then_some(id)
    }

    pub(crate) fn at_endpoints(&self, memo: MemoId, deck: DeckId) -> Result<Option<ViewId>, Error> {
        let head = self.address.memos.original(memo)?.views.head();
        Ok(self
            .memo_views(head)
            .find(|(_, view)| view.deck == deck.directory_position().slot())
            .map(|(key, view)| self.view_id(key, view))
            .filter(|id| id.deck() == deck))
    }

    pub(crate) fn link_view(&mut self, id: ViewId, mut view: View) {
        assert!(view.connects(id));
        let at = id.position.slot();
        let memo = self
            .address
            .memos
            .original_mut(id.memo())
            .expect("retained address");
        // The first View is part of the initial Memo publication.
        assert!(
            memo.views.len() == 0 || memo.admits_project(),
            "preflighted View"
        );
        let previous = memo.views.insert_after_head(at);
        let next = previous.and_then(|head| {
            self.views
                .published_at(head.index())
                .expect("original head")
                .1
                .memo_links
                .next
        });
        let deck_next = self
            .deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .prepend(at);
        let views = &mut self.views;
        view.memo_links = Neighbours::insert(views, at, previous, next, View::memo_links);
        view.deck_links = Neighbours::insert(views, at, None, deck_next, View::deck_links);
        let position = views.reserve().expect("preflighted View");
        assert_eq!(id.position, position.key());
        assert!(views.publish(position, view).is_ok());
    }

    pub(crate) fn unlink_view(&mut self, id: ViewId) {
        let record = self.retained_view(id).expect("settled View");
        let (memo, deck) = (record.memo_links, record.deck_links);
        let at = id.position.slot();
        memo.unlink(&mut self.views, at, View::memo_links);
        deck.unlink(&mut self.views, at, View::deck_links);
        self.address
            .memos
            .original_mut(id.memo())
            .expect("retained Memo")
            .settle_view(at, memo.next);
        self.deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .unlink(at, deck.next);
        self.views
            .detach(id.position)
            .expect("original settled View");
        let (duty, _) = self.views.reclaim(id.position).expect("detached View");
        self.views.release(duty).expect("original position");
    }

    pub(crate) fn next_deck_view_link(&self, id: ViewId) -> Result<Option<ViewId>, Error> {
        Ok(self.follow_view(self.retained_view(id)?.deck_links.next))
    }
}
