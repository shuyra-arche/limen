//! Intrusive links into prepaid positions under their owner's protection.
//! Keys never escape their bank. The owner checks identity and eligibility
//! before changing links, and remains responsible for the member itself.

/// One pair per simultaneous membership. The lookup selects that pair on
/// an original neighbour, including when the bank has several orderings.
#[derive(Clone, Copy, Eq, PartialEq)]
#[must_use]
pub(crate) struct Neighbours<K> {
    previous: Option<K>,
    pub(crate) next: Option<K>,
}

impl<K: Copy + Eq> Neighbours<K> {
    pub(crate) const EMPTY: Self = Self {
        previous: None,
        next: None,
    };

    pub(crate) fn insert<B: ?Sized>(
        bank: &mut B,
        id: K,
        previous: Option<K>,
        next: Option<K>,
        links: impl Fn(&mut B, K) -> &mut Self,
    ) -> Self {
        if let Some(before) = previous {
            let before = links(bank, before);
            assert!(before.next == next, "original successor");
            before.next = Some(id);
        }
        if let Some(after) = next {
            let after = links(bank, after);
            assert!(after.previous == previous, "original predecessor");
            after.previous = Some(id);
        }
        Self { previous, next }
    }

    pub(crate) fn unlink<B: ?Sized>(
        self,
        bank: &mut B,
        id: K,
        links: impl Fn(&mut B, K) -> &mut Self,
    ) {
        if let Some(previous) = self.previous {
            let before = links(bank, previous);
            assert!(before.next == Some(id), "original forward link");
            before.next = self.next;
        }
        if let Some(next) = self.next {
            let after = links(bank, next);
            assert!(after.previous == Some(id), "original backward link");
            after.previous = self.previous;
        }
    }
}

/// FIFO endpoints for lists that can also lose an interior member.
pub(crate) struct Fifo<K> {
    first: Option<K>,
    last: Option<K>,
}

impl<K: Copy + Eq> Fifo<K> {
    pub(crate) const fn new() -> Self {
        Self {
            first: None,
            last: None,
        }
    }

    pub(crate) fn first(&self) -> Option<K> {
        self.first
    }

    pub(crate) fn last(&self) -> Option<K> {
        self.last
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.first.is_none() && self.last.is_none()
    }

    /// The caller installs the returned links on the new member before
    /// publishing or leaving this owner's protection.
    pub(crate) fn append<B: ?Sized>(
        &mut self,
        bank: &mut B,
        id: K,
        links: impl Fn(&mut B, K) -> &mut Neighbours<K>,
    ) -> Neighbours<K> {
        assert!(self.first != Some(id) && self.last != Some(id));
        let member = Neighbours::insert(bank, id, self.last, None, links);
        if self.last.replace(id).is_none() {
            assert!(self.first.replace(id).is_none());
        }
        member
    }

    pub(crate) fn unlink<B: ?Sized>(
        &mut self,
        bank: &mut B,
        id: K,
        links: impl Fn(&mut B, K) -> &mut Neighbours<K>,
    ) {
        let member = *links(bank, id);
        member.unlink(bank, id, links);
        if member.previous.is_none() {
            assert!(self.first == Some(id));
            self.first = member.next;
        }
        if member.next.is_none() {
            assert!(self.last == Some(id));
            self.last = member.previous;
        }
    }
}

/// Counted membership at an endpoint. New members may become the head
/// or follow the retained first member. Only this endpoint owns its count.
pub(crate) struct Members<Id> {
    head: Option<Id>,
    len: usize,
}

impl<Id: Copy + Eq> Members<Id> {
    pub(crate) fn new() -> Self {
        Self { head: None, len: 0 }
    }

    pub(crate) fn head(&self) -> Option<Id> {
        self.head
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Reclaim an endpoint only when both the membership count and
    /// the discoverable head have settled.
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0 && self.head.is_none()
    }

    pub(crate) fn prepend(&mut self, id: Id) -> Option<Id> {
        self.len += 1;
        self.head.replace(id)
    }

    pub(crate) fn insert_after_head(&mut self, id: Id) -> Option<Id> {
        self.len += 1;
        let head = self.head;
        self.head.get_or_insert(id);
        head
    }

    pub(crate) fn unlink(&mut self, id: Id, next: Option<Id>) {
        if self.head == Some(id) {
            self.head = next;
        }
        self.len = self.len.checked_sub(1).expect("retained member");
        debug_assert_eq!(self.head.is_none(), self.len == 0);
    }
}

#[cfg(test)]
#[path = "../../../tests/utils/list.rs"]
mod tests;
