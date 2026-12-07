use super::{Index, PendLocator, UseTarget};
use crate::basis::pend::Error;

#[test]
fn terminal_ordinal_refuses_new_edges_without_consuming_index_capacity() {
    let mut children = Index::<PendLocator, 2>::new();
    children.last = u64::MAX - 1;
    assert_eq!(children.access().prepare().unwrap().ordinal, u64::MAX);
    assert!(matches!(
        children.access().prepare_after(1),
        Err(Error::OrdinalExhausted)
    ));
    assert!(children.is_empty());

    let mut uses = Index::<UseTarget, 2>::new();
    uses.last = u64::MAX;
    assert!(matches!(
        uses.access().prepare(),
        Err(Error::OrdinalExhausted)
    ));
    assert!(uses.is_empty());
    assert_eq!(uses.last, u64::MAX);
}
