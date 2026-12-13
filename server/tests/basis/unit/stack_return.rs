//! Check the exact original lease before a new mapping can displace it.
use super::StackPool;
use core::ops::Range;

impl StackPool {
    fn assert_returned(&self, stack: Range<usize>) {
        let mut cursor = self.free;
        let mut found = 0;
        for _ in 0..self.supply.len() {
            let Some(index) = cursor else { break };
            let range = self.mapped[index]
                .as_ref()
                .map_or_else(|| self.supply[index].stack_range(), |m| m.range.clone());
            found += usize::from(range == stack);
            cursor = self.next[index];
        }
        assert!(cursor.is_none(), "duplicate stack return");
        assert_eq!(found, 1);
    }
}

impl<B: 'static> super::super::Units<B> {
    pub(crate) fn assert_returned(&self, stack: Range<usize>) {
        self.supply.assert_returned(stack)
    }
}
