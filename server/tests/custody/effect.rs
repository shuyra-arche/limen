//! Exercise the actual private effect operations with the server's original
//! Grip and View identities. Rebuild the crate-local position helpers here.
#![no_std]
#![allow(dead_code)]

#[allow(unused_imports)]
#[path = "../../src/utils/identity/mod.rs"]
mod identity;
mod utils {
    pub(crate) use crate::identity;
}
mod basis {
    pub(crate) use limen_server::basis::material;
    pub(crate) mod mapping {
        pub(crate) use limen_server::basis::mapping::{Error, ViewId};
        pub(crate) mod view {
            pub(crate) type EffectPosition = (super::ViewId, crate::identity::treaty::Slot);
        }
    }
}
#[path = "../../src/custody/effect.rs"]
mod effect;

use basis::{mapping::ViewId, material::grip};
use effect::{EffectStorage, Effects};
use identity::treaty::Slot;

fn idle(owner: &mut Effects<'_, u64>, view: ViewId) {
    let vacancy = owner.vacancy().unwrap();
    #[cfg(alias)]
    let _other = owner.vacancy();
    vacancy.publish(view, 1);
    #[cfg(replay)]
    vacancy.publish(view, 2);
}

fn staged(owner: &mut Effects<'static, u64, Option<Slot>>, id: grip::Id, view: ViewId) {
    let vacancy = owner.free_effect().unwrap();
    #[cfg(alias)]
    let _other = owner.free_effect();
    vacancy.stage(id, 1);
    #[cfg(replay)]
    vacancy.stage(id, 2);
    let original = owner.staged(id).unwrap();
    #[cfg(alias)]
    let _cancel = owner.cancel(|_| Ok(()));
    let _native = original.native();
    original.accept(view);
    #[cfg(replay)]
    original.accept(view);
}

fn single(owner: &EffectStorage<u64, 1>) -> Option<ViewId> {
    owner.original()
}

#[cfg(wrong_path)]
fn substitute(
    cpu: &mut Effects<'static, u64, Option<Slot>>,
    device: &mut Effects<'_, u64>,
    pair: &EffectStorage<u64, 2>,
    id: grip::Id,
    view: ViewId,
) {
    cpu.free_effect().unwrap().publish(view, 1);
    device.vacancy().unwrap().stage(id, 1);
    let _ = pair.original();
}
