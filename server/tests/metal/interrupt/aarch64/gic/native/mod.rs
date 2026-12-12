use guest::platform::Vector;
use limen_server::entry::boot;
use uefi_fixture as fixture;

use {
    metal::processor::treaty::ProcessorId,
    metal_aarch64::{
        chrono::{counter::VirtualCounter, description::GenericCounter},
        interrupt::gic::GicV3,
    },
};

#[path = "../../../../chrono/observation.rs"]
mod clock;

mod occupied;
mod scenario;
mod sve;
mod timer;

pub fn check(mut boot: boot::Boot<'_>, scalable: Vector) {
    fixture::check_handoff(&boot, None);
    occupied::admit(&mut boot);
    let tree = boot.device_tree_description().unwrap();
    let description = GenericCounter::describe(&tree).unwrap().unwrap();
    assert!(
        unsafe {
            VirtualCounter::admit::<guest::CounterRegister>(description, boot.processor() ^ 1)
        }
        .is_err()
    );
    let local =
        unsafe { VirtualCounter::admit::<guest::CounterRegister>(description, boot.processor()) }
            .unwrap();
    let distinct =
        unsafe { VirtualCounter::admit::<guest::CounterRegister>(description, boot.processor()) }
            .unwrap();
    let processor = ProcessorId::new(boot.processor());
    assert_eq!(local.clock().processor(), processor.get());
    assert!(
        local
            .clock()
            .sample()
            .unwrap()
            .elapsed_since(distinct.clock().sample().unwrap())
            .is_none()
    );
    clock::observe(local.clock());
    let controller = GicV3::read(&tree).unwrap().expect("GIC description");
    scenario::check(&tree, controller, boot.processor(), scalable);
}
