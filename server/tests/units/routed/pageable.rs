use super::{PAGEABLE_INPUT, PAGEABLE_OUTPUT, ROUTE_CASES, route_words};

pub(in super::super) fn configure_pageable_calls(route: u64, receipt: u64, id: [u64; 2]) {
    use limen_treaty::control::{FORGET, RECALL, REQUEST};
    const DONE: u64 = 4 << 16;
    const REQUEST_BUFFER: u64 = REQUEST | (1 << 32);
    const RECALL_BUFFER: u64 = RECALL | (1 << 32);
    const ADDRESS: u64 = (7 << 16) | 10;
    // The next page contains the fixed route table, outside the recovery
    // View. Neither refusal may publish or consume the first sequence.
    const LAST_WORD: u64 = ROUTE_CASES - 8;
    let cases = [
        [
            REQUEST_BUFFER,
            route,
            1,
            LAST_WORD,
            16,
            PAGEABLE_OUTPUT,
            40,
            ADDRESS,
            0,
            0,
        ],
        [
            REQUEST_BUFFER,
            route,
            1,
            PAGEABLE_INPUT,
            16,
            LAST_WORD,
            40,
            ADDRESS,
            0,
            0,
        ],
        [
            REQUEST_BUFFER,
            route,
            1,
            PAGEABLE_INPUT,
            16,
            PAGEABLE_OUTPUT,
            40,
            DONE,
            40,
            0,
        ],
        // Exactly one word fits at the end of the View. Recall must report
        // the required size without overwriting the pager's tail sentinel.
        [
            RECALL_BUFFER,
            receipt,
            1,
            1,
            LAST_WORD,
            8,
            0,
            DONE | 11,
            40,
            0,
        ],
        [FORGET, receipt, 1, 0, 0, 0, 0, 6 << 16, 0, 0],
        [
            REQUEST_BUFFER,
            route,
            2,
            PAGEABLE_INPUT,
            16,
            PAGEABLE_OUTPUT,
            40,
            DONE | 10,
            0,
            0,
        ],
        [
            RECALL_BUFFER,
            receipt,
            2,
            1,
            PAGEABLE_OUTPUT,
            40,
            0,
            DONE,
            40,
            0,
        ],
        [FORGET, receipt, 2, 0, 0, 0, 0, 6 << 16, 0, 0],
    ];
    let words = route_words();
    let [low, high] = id;
    unsafe {
        words.write(ROUTE_CASES + 56);
        words.add(1).write(cases.len() as u64);
        words
            .add(2)
            .cast::<[u64; 5]>()
            .write([low, high, 4097, 1 << 16, 1]);
        words.add(7).cast::<[[u64; 10]; _]>().write(cases);
    }
}
