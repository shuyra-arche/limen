//! The two memberships of a live View. Both endpoints and the View stay
//! published until unlink under the same Nest Turn. Only these private
//! links use bare slots. Every incoming key is checked at all three owners.
use super::{Error, MemoId, View, ViewId};
use crate::{
    basis::{
        mapping::{DeckId, NestId, State},
        pend::{Registration, UseTarget},
    },
    utils::{
        identity::treaty::{GenerationTable, Key, ReserveError, Slot, TableStorage},
        index::list::Neighbours,
    },
};

pub(in crate::basis::mapping) type Views = GenerationTable<'static, (), View>;

pub type ViewStorage<const N: usize> = TableStorage<View, N>;

/// The exact Memo and View positions relative to a retained Deck.
pub(crate) type ViewPositions = (Key<()>, Key<()>);

impl ViewId {
    pub(in crate::basis::mapping) fn prepare(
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
        Ok(Self::at(deck, (memo.local(), position)))
    }

    // A retained result fixes its exact Deck, even after both endpoints
    // have left the directory. Keep both local keys, including generations.
    pub(crate) fn positions(self, deck: DeckId) -> ViewPositions {
        assert_eq!(self.deck(), deck);
        (self.memo.local(), self.position)
    }

    pub(crate) fn at(deck: DeckId, (memo, position): ViewPositions) -> Self {
        Self {
            memo: MemoId::at(deck.nest(), memo),
            deck: deck.local(),
            position,
        }
    }
}

impl View {
    pub(super) fn connects(&self, id: ViewId) -> bool {
        self.memo == id.memo.local().slot() && self.deck == id.deck.slot()
    }

    pub(in crate::basis::mapping) fn cell(&self) -> crate::basis::cell::CellId {
        self.access.id().cell()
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
    fn view_id(&self, nest: NestId, position: Key<()>, view: &View) -> ViewId {
        let (memo, _) = self
            .memos
            .records()
            .published_at(view.memo.index())
            .expect("retained Memo");
        let deck = self.decks.position(view.deck);
        ViewId {
            memo: MemoId::at(nest, memo),
            deck,
            position,
        }
    }

    pub(in crate::basis::mapping) fn follow_view(
        &self,
        nest: NestId,
        link: Option<Slot>,
    ) -> Option<ViewId> {
        self.nest(nest).ok()?;
        let (position, view) = self
            .views
            .published_at(link?.index())
            .expect("retained View link");
        Some(self.view_id(nest, position, view))
    }

    pub(in crate::basis::mapping) fn retained_view(&self, id: ViewId) -> Result<&View, Error> {
        self.memo(id.memo())?;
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
        self.nest(nest).ok()?;
        let key = nest.use_identity::<ViewId>(target)?;
        let position = key.local();
        Some(self.view_id(nest, position, self.views.get(position)?))
    }

    pub(crate) fn at_endpoints(&self, memo: MemoId, deck: DeckId) -> Result<Option<ViewId>, Error> {
        let head = self.memo(memo)?.views.head();
        Ok(self
            .memo_views(head)
            .find(|(_, view)| view.deck == deck.local().slot())
            .map(|(key, view)| self.view_id(memo.nest(), key, view))
            .filter(|id| id.deck() == deck))
    }

    pub(in crate::basis::mapping) fn link_view(&mut self, id: ViewId, mut view: View) {
        assert!(view.connects(id));
        let at = id.position.slot();
        let memo = self.memo_mut(id.memo()).expect("retained address");
        // The first View is part of the initial Memo publication.
        assert!(
            memo.views.is_empty() || memo.admits_project(),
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
        views.publish_next(id.position, view);
    }

    pub(crate) fn unlink_view(&mut self, id: ViewId) {
        let record = self.retained_view(id).expect("settled View");
        let (memo, deck) = (record.memo_links, record.deck_links);
        let at = id.position.slot();
        memo.unlink(&mut self.views, at, View::memo_links);
        deck.unlink(&mut self.views, at, View::deck_links);
        self.memo_mut(id.memo())
            .expect("retained Memo")
            .settle_view(at, memo.next);
        self.deck_mut(id.deck())
            .expect("retained Deck")
            .views
            .unlink(at, deck.next);
        self.views
            .remove_settled(id.position)
            .expect("settled View");
    }

    pub(crate) fn next_deck_view_link(&self, id: ViewId) -> Result<Option<ViewId>, Error> {
        Ok(self.follow_view(id.memo().nest(), self.retained_view(id)?.deck_links.next))
    }
}
