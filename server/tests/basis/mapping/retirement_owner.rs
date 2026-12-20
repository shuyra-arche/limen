//! Recover the original Nest close position from the publishing Cage.
use limen_server::{
    basis::{
        cage::{ObjectProgress, Published, ReturnedObject},
        mapping::{NestClose, NestOwner},
    },
    utils::sync::treaty::TurnMode::Fast,
};

pub(super) fn detach(
    object: &Published<NestOwner>,
    receiver: &'static NestClose,
) -> (NestOwner, ReturnedObject<NestOwner>) {
    object.revoke(Fast).unwrap();
    for _ in 0..16 {
        if object.advance(Fast).unwrap() == ObjectProgress::Detached {
            let returned = receiver.returned().unwrap().unwrap();
            return (returned.take().unwrap(), returned);
        }
    }
    panic!("management origin still retains a use");
}

#[path = "../pend/find.rs"]
mod find;
pub(super) use find::record as root;
