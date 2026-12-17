//! Wire assertions run by User8004 in the caller's own mappings.
use super::{OBSERVER_STACK, PAGE, PAGEABLE_INPUT, ROUTE_CASES, pager_image, route_words};
use core::mem::size_of_val;
use limen_treaty::control::{FORGET, RECALL, REQUEST};
use metal::processor::treaty::user::Image;
pub(super) const DONE: u64 = 4 << 16;
pub(super) const REJECTED: u64 = 3 << 16;
const BUFFER: u64 = 1 << 32;
const WORDS: usize = 250;
const INPUT_WORDS: usize = 32;
const OUTPUT: u64 = PAGEABLE_INPUT + INPUT_WORDS as u64 * 8;
pub(super) fn image(index: usize) -> Image {
    assert!(index < 2);
    let mut result = Image {
        entry: super::super::user::delivery_entry(),
        arguments: ROUTE_CASES as usize + index * WORDS * 8,
        readonly: (ROUTE_CASES as usize, (ROUTE_CASES + PAGE) as usize),
        ..pager_image()
    };
    if index == 1 {
        result.stack = (OBSERVER_STACK + PAGE) as usize;
        result.writable_stack = (OBSERVER_STACK as usize, result.stack);
    }
    result
}

/// One half of the read-only test page. Construct both scripts before admission.
pub(super) struct Script {
    base: *mut u64,
    route: u64,
    receipt: u64,
    output: u64,
    cursor: usize,
    rows: u64,
    sequence: u64,
}
impl Script {
    pub(super) fn new(index: usize, route: u64, receipt: u64) -> Self {
        assert!(index < 2);
        Self {
            base: unsafe { route_words().add(index * WORDS) },
            route,
            receipt,
            output: if index == 1 {
                super::super::user::SENDER_OUTPUT
            } else {
                OUTPUT
            },
            cursor: 1,
            rows: 0,
            sequence: 0,
        }
    }
    pub(super) fn local(index: usize, route: u64, receipt: u64) -> Self {
        Self {
            output: OUTPUT,
            ..Self::new(index, route, receipt)
        }
    }
    fn row(&mut self, header: [u64; 10], input: &[u64], output: &[u64]) {
        assert!(input.len() <= INPUT_WORDS && output.len() <= 19);
        assert!(self.cursor + header.len() + input.len() + output.len() <= WORDS);
        for words in [header.as_slice(), input, output] {
            unsafe {
                self.base
                    .add(self.cursor)
                    .copy_from_nonoverlapping(words.as_ptr(), words.len())
            };
            self.cursor += words.len();
        }
        self.rows += 1;
    }
    fn forget(&mut self) {
        self.row(
            [
                FORGET,
                self.receipt,
                self.sequence,
                0,
                0,
                0,
                0,
                6 << 16,
                0,
                0,
            ],
            &[],
            &[],
        );
    }
    fn buffer(&mut self, input: &[u64], expected: &[u64], tag: u64, replay: bool) {
        self.sequence += 1;
        let seq = self.sequence;
        let bytes = size_of_val(expected) as u64;
        let short = bytes == 152;
        self.row(
            [
                REQUEST | BUFFER,
                self.route,
                seq,
                PAGEABLE_INPUT,
                size_of_val(input) as u64,
                self.output,
                if short { 8 } else { bytes.max(8) },
                if short { DONE | 11 } else { tag },
                bytes,
                0,
            ],
            input,
            if short { &[] } else { expected },
        );
        if replay {
            // Original sequence wins even over invalid replacement addresses.
            self.row(
                [
                    REQUEST | BUFFER,
                    self.route,
                    seq,
                    u64::MAX,
                    0,
                    1,
                    5,
                    8,
                    0,
                    0,
                ],
                &[],
                &[],
            );
        }
        if short || replay {
            assert!(!expected.is_empty());
            self.row(
                [
                    RECALL | BUFFER,
                    self.receipt,
                    seq,
                    1,
                    self.output,
                    bytes,
                    0,
                    tag,
                    bytes,
                    0,
                ],
                &[],
                expected,
            );
        }
        self.forget();
    }
    pub(super) fn call(&mut self, input: &[u64], expected: &[u64]) {
        self.buffer(input, expected, DONE, false)
    }
    pub(super) fn replay(&mut self, input: &[u64], expected: &[u64]) {
        self.buffer(input, expected, DONE, true)
    }
    pub(super) fn reject(&mut self, input: &[u64], reason: u64) {
        self.buffer(input, &[reason, 0], REJECTED, false)
    }
    /// The winner is not known when we seal the read-only script. Exit with
    /// the actual tag and result word so both callers can be checked together.
    pub(super) fn outcome(&mut self, input: &[u64]) {
        self.result(input, u64::MAX, &[]);
    }
    pub(super) fn open_outcome(&mut self, input: &[u64], identity: [u64; 2]) {
        self.result(input, u64::MAX - 1, &identity);
    }
    fn result(&mut self, input: &[u64], marker: u64, expected: &[u64]) {
        self.sequence += 1;
        self.row(
            [
                REQUEST | BUFFER,
                self.route,
                self.sequence,
                PAGEABLE_INPUT,
                size_of_val(input) as u64,
                self.output,
                16,
                marker,
                0,
                0,
            ],
            input,
            expected,
        );
    }
    pub(super) fn identify(&mut self, request: u64, receipt: u64, expected: [u64; 2]) {
        self.row(
            [
                RECALL,
                receipt,
                0,
                2,
                request,
                7,
                1,
                0,
                expected[0],
                expected[1],
            ],
            &[],
            &[],
        );
    }
    pub(super) fn pull(&mut self, source: u64, deliver: u64, expect: [u64; 3]) {
        self.sequence += 1;
        self.row(
            [
                REQUEST,
                self.route,
                self.sequence,
                5,
                source,
                deliver,
                1,
                expect[0],
                expect[1],
                expect[2],
            ],
            &[],
            &[],
        );
        self.forget();
    }
    pub(super) fn finish(self) -> u64 {
        assert!(self.rows > 0);
        unsafe { self.base.write(self.rows) };
        self.sequence
    }
}
