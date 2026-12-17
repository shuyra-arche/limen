use super::{ByteOffset, ByteRange, pages};

#[test]
fn select_covers_the_half_open_byte_window_without_rounding_past_its_end() {
    let top = u64::MAX;
    for (start, end, first, limit) in [
        (0, 1, 0, 1),
        (4095, 4096, 0, 1),
        (4095, 4097, 0, 2),
        (4096, 4097, 1, 2),
        (4096, 8192, 1, 2),
        (top - 1, top, top / 4096, top / 4096 + 1),
    ] {
        let range = ByteRange::new(ByteOffset::new(start), ByteOffset::new(end)).unwrap();
        let selected = pages(range);
        assert_eq!(
            (selected.start().get(), selected.end().get()),
            (first, limit)
        );
    }
}
