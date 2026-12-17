use super::*;

fn window(base: u64, count: u64, size: u64) -> PageWindow {
    PageWindow {
        pages: PageOffset::new(base).range(PageCount::new(count)).unwrap(),
        granule: PageSize::new(size).unwrap(),
    }
}

fn interval(start: u64, bytes: u64) -> NestRange {
    NestAddress::new(start)
        .range(ByteLength::new(bytes))
        .unwrap()
}

#[test]
fn fault_and_publication_choose_the_same_original_page() {
    for size in [1, 4096, 2 << 20] {
        for base in [0, 17, u64::MAX - 3] {
            let pages = window(base, 3, size);
            let span = interval(size * 5, size * 3);
            for index in 0..3 {
                let start = (5 + index) * size;
                let expected = MappedPage {
                    range: interval(start, size),
                    offset: PageOffset::new(base + index),
                };
                for address in [start, start + size - 1] {
                    assert_eq!(
                        pages.locate(span, NestAddress::new(address)).unwrap(),
                        expected
                    );
                }
            }
            assert!(pages.locate(span, NestAddress::new(size * 5 - 1)).is_none());
            assert!(pages.locate(span, span.end()).is_none());
        }
    }
}

#[test]
fn a_misaligned_or_mismatched_window_never_selects_a_page() {
    let pages = window(7, 2, 4096);
    for span in [interval(1, 8192), interval(4096, 4096), interval(0, 12288)] {
        assert!(!pages.covers(span));
        assert!(pages.locate(span, span.start()).is_none());
    }
    let overflowing = window(0, (u64::MAX / 4096) + 2, 4096);
    assert!(!overflowing.fits(4096));
}
