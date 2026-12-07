//! Keep the admitted hardware clock resident across the dispatcher switch.

use core::mem::MaybeUninit;
use guest::Boot;
use limen_server::metal::chrono::treaty::Clock;

#[cfg(any(target_arch = "riscv64", target_arch = "aarch64"))]
fn tree(
    boot: &Boot<'_>,
) -> limen_server::metal::platform::description::treaty::devicetree::DeviceTree<'static> {
    use limen_server::metal::platform::description::treaty::devicetree::DeviceTree;
    static mut TREE: [u8; 2 * 1024 * 1024] = [0; 2 * 1024 * 1024];
    let original = boot
        .device_tree_description()
        .expect("checked original DTB");
    let bytes = original.bytes();
    let storage = unsafe { &mut *(&raw mut TREE) };
    let retained = storage
        .get_mut(..bytes.len())
        .expect("resident DTB capacity");
    retained.copy_from_slice(bytes);
    DeviceTree::new(retained).expect("retained checked DTB")
}

pub fn admit(boot: &Boot<'_>) -> &'static Clock {
    #[cfg(target_os = "uefi")]
    uefi_fixture::check_handoff(boot, None);

    #[cfg(target_arch = "riscv64")]
    let clock = {
        use limen_server::metal::chrono::riscv64::{counter::Counter, description::RiscvTimebase};
        static mut COUNTER: MaybeUninit<Counter<'static>> = MaybeUninit::uninit();
        let tree = tree(boot);
        let timebase = RiscvTimebase::describe(&tree).unwrap().unwrap();
        let counter = unsafe { Counter::admit(timebase, boot.processor() as u64) }.unwrap();
        unsafe { (&mut *(&raw mut COUNTER)).write(counter) }.clock()
    };
    #[cfg(target_arch = "aarch64")]
    let clock = {
        use limen_server::metal::chrono::aarch64::{
            counter::VirtualCounter, description::GenericCounter,
        };
        static mut COUNTER: MaybeUninit<VirtualCounter<'static>> = MaybeUninit::uninit();
        let tree = tree(boot);
        let description = GenericCounter::describe(&tree).unwrap().unwrap();
        let counter = unsafe { VirtualCounter::admit(description, boot.processor()) }.unwrap();
        unsafe { (&mut *(&raw mut COUNTER)).write(counter) }.clock()
    };
    #[cfg(target_arch = "x86_64")]
    let clock = {
        use limen_server::metal::chrono::hpet::Hpet;
        static mut COUNTER: MaybeUninit<Hpet> = MaybeUninit::uninit();
        let counter = unsafe { uefi_fixture::q35::hpet(boot) };
        unsafe { (&mut *(&raw mut COUNTER)).write(counter) }.clock()
    };
    assert_eq!(clock.processor(), boot.processor());
    clock
}
