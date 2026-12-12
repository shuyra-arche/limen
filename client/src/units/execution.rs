use limen_treaty::{
    model::Handle,
    units::execution::{CONTRACT, Submit},
};

use crate::{Client, Error, Operation, Reply, transport::Transport};

pub type Execution<T> = Client<T, Submit>;

impl Operation for Submit {
    type Output = ();
    const CONTRACT: u64 = CONTRACT;

    fn register(self) -> [u64; 4] {
        self.words()
    }

    fn decode(words: [u64; 2]) -> Option<()> {
        (words == [0, 0]).then_some(())
    }
}

impl<T: Transport> Client<T, Submit> {
    pub fn submit(&mut self, unit: Handle) -> Result<Reply<()>, Error> {
        self.request(Submit(unit))
    }
}
