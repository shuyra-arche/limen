use super::{Completion, Queue};

#[test]
fn resident_ring_wraps_without_rewriting_unrelated_words() {
    let mut queue = Queue::EMPTY;
    let mut tail = 255;
    queue.push(&mut tail, [1, 2]);
    assert_eq!(tail, 0);
    queue.push(&mut tail, [3, 4]);
    assert_eq!(tail, 1);
    assert_eq!(queue.0[255], [1, 2]);
    assert_eq!(queue.0[0], [3, 4]);
    assert!(queue.0[1..255].iter().all(|words| *words == [0; 2]));
    assert_eq!(size_of::<Queue>(), 4096);
    assert_eq!(align_of::<Queue>(), 4096);
}

#[test]
fn completion_word_retains_device_value_until_original_producer_clears_it() {
    let mut completion = Completion::zeroed();
    assert_eq!(completion.observe(), 0);
    unsafe { completion.0.get().write_volatile(41) };
    assert_eq!(completion.observe(), 41);
    completion.clear();
    assert_eq!(completion.observe(), 0);
    assert_eq!(size_of::<Completion>(), 8);
    assert_eq!(align_of::<Completion>(), 8);
}
