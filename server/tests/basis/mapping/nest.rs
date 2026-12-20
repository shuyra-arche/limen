use super::*;

fn range(start: u64, end: u64) -> NestRange {
    NestRange::new(NestAddress::new(start), NestAddress::new(end)).unwrap()
}

#[test]
fn a_suffix_cannot_omit_the_end_or_cross_either_bound() {
    let window = range(10, 20);
    let layout = Layout::new(Some(window));
    assert!(layout.covers(window));
    assert!(!layout.covers(range(9, 20)));
    assert!(!layout.covers(range(10, 21)));
    assert!(Layout::new(None).covers(range(9, 21)));
    assert_eq!(suffix(window, NestAddress::new(9)), None);
    assert_eq!(suffix(window, NestAddress::new(10)), Some(window));
    assert_eq!(suffix(window, NestAddress::new(19)), Some(range(19, 20)));
    assert_eq!(suffix(window, NestAddress::new(20)), None);
}

#[test]
fn aligned_search_observes_the_callers_conflicts_and_never_wraps() {
    let floor = NestAddress::new(4);
    let granule = PageSize::new(4).unwrap();
    let occupied = [range(2, 5), range(10, 11), range(16, 18)];
    let conflict = |probe| occupied.into_iter().find(|hit| hit.overlaps(probe));
    assert_eq!(
        first_fit(range(0, 16), floor, granule, 4, conflict),
        Ok(range(12, 16))
    );
    assert_eq!(
        first_fit(range(0, 15), floor, granule, 4, conflict),
        Err(NoFit::Capacity)
    );
    assert_eq!(
        first_fit(range(0, 8), floor, granule, 4, |_| None),
        Ok(range(4, 8))
    );
    assert_eq!(
        first_fit(range(4, 8), floor, granule, 0, |_| None),
        Err(NoFit::Scope)
    );
    for start in [u64::MAX - 1, u64::MAX - 3] {
        assert_eq!(
            first_fit(range(start, u64::MAX), floor, granule, 4, |_| None),
            Err(NoFit::Scope)
        );
    }
}
