use limen_treaty::{
    model::Handle,
    units::communication::sign::{CONTRACT, Outcome, Wait},
};

use crate::{Client, Error, Operation, Reply, transport::Transport};

/// One source, no deadline, Resolved return.
pub type Sign<T> = Client<T, Wait>;

impl Operation for Wait {
    type Output = Outcome;
    const CONTRACT: u64 = CONTRACT;

    fn register(self) -> [u64; 4] {
        self.words()
    }

    fn decode(words: [u64; 2]) -> Option<Outcome> {
        Outcome::decode(words)
    }
}

impl<T: Transport> Client<T, Wait> {
    pub fn wait(&mut self, source: Handle) -> Result<Reply<Outcome>, Error> {
        self.request(Wait(source))
    }
}
