use super::{Controller, Page, binding, boot_diagnostic, iommu, order, pci, physical};
use iommu::{
    Context, Refresh,
    translation::{Access, GuestPage, Roots},
};
use limen_server::metal::memory::mmu::treaty::{BindingControl, BindingProgress};

#[repr(align(16384))]
struct WideRoot([u64; 2048]);
static mut ROOT: WideRoot = WideRoot([0; 2048]);
static mut SECOND: [Page; 2] = [const { Page([0; 512]) }; 2];
static mut FIRST: [Page; 3] = [const { Page([0; 512]) }; 3];
static mut NEW_TABLE: Page = Page([0; 512]);
static mut NEW_DATA: Page = Page([0; 512]);
static mut DATA: Page = Page([0; 512]);

fn guest(index: u64) -> GuestPage {
    GuestPage::new((1 << 39) + index * 4096).unwrap()
}

pub(super) fn check(controller: &mut Controller<'_>, endpoint: &mut pci::Edu) {
    const IOVA: u32 = 0x1000;
    const TAG: u32 = 0xb17a_915d;
    let profile = controller.profile();
    assert!(profile.sv39x4);
    let root = unsafe { &mut *(&raw mut ROOT) };
    let second = unsafe { &mut *(&raw mut SECOND) };
    let first = unsafe { &mut *(&raw mut FIRST) };
    let data = &raw mut DATA;
    let word = data.cast::<u32>();
    // The x4 root selects an index beyond the ordinary 512-entry Sv39 root.
    // Every first-stage page is fetched through a distinct guest page.
    root.0[512] = profile.branch(physical(&second[0])).unwrap();
    second[0].0[0] = profile.branch(physical(&second[1])).unwrap();
    for (i, table) in first.iter().enumerate() {
        second[1].0[i + 1] = profile.leaf(physical(table), Access::ReadWrite).unwrap();
    }
    let stage_two_leaf = |access| profile.leaf(physical(data), access).unwrap();
    second[1].0[4] = stage_two_leaf(Access::ReadWrite);
    first[0].0[0] = guest(2).branch();
    first[1].0[0] = guest(3).branch();
    first[2].0[1] = guest(4).leaf(Access::ReadWrite);
    order();

    let context = Context {
        device: endpoint.input(),
        root: Roots::Nested {
            first: guest(1),
            second: physical(root),
            gscid: 7,
        },
        pscid: 1,
    };
    endpoint.source.stop().unwrap();
    let original = unsafe { binding::bind(controller, context) };
    unsafe { endpoint.source.enable() }.unwrap();
    let refresh = |controller: &mut Controller<'_>, scope| {
        let cmd = unsafe { BindingControl::begin_refresh(controller, original, scope) }.unwrap();
        binding::settle(controller, cmd);
    };
    unsafe { word.write_volatile(TAG) };
    order();
    endpoint.transfer(IOVA, false);
    unsafe { word.write_volatile(0) };
    order();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, TAG);

    // Deny writes at the second stage while the first still allows them.
    endpoint.source.stop().unwrap();
    unsafe { (&raw mut second[1].0[4]).write_volatile(stage_two_leaf(Access::Read)) };
    order();
    refresh(controller, Refresh::SecondStage);
    unsafe { endpoint.source.enable() }.unwrap();
    unsafe { word.write_volatile(!TAG) };
    order();
    endpoint.transfer(IOVA, false);
    unsafe { word.write_volatile(0) };
    order();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);

    // Restore the second stage alone and verify the read performed under
    // its previous read-only permission actually reached the original word.
    endpoint.source.stop().unwrap();
    unsafe { (&raw mut second[1].0[4]).write_volatile(stage_two_leaf(Access::ReadWrite)) };
    order();
    refresh(controller, Refresh::SecondStage);
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);

    // The same write is independently gated by the first stage.
    endpoint.source.stop().unwrap();
    unsafe {
        (&raw mut first[2].0[1]).write_volatile(guest(4).leaf(Access::Read));
        word.write_volatile(0);
    }
    order();
    refresh(controller, Refresh::FirstStage);
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);
    endpoint.source.stop().unwrap();
    unsafe { (&raw mut first[2].0[1]).write_volatile(guest(4).leaf(Access::ReadWrite)) };
    order();
    refresh(controller, Refresh::FirstStage);
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);

    // A missing first-stage table backing must also deny access despite
    // both payload entries allowing writes. Flush cached translations.
    endpoint.source.stop().unwrap();
    unsafe {
        word.write_volatile(0);
        (&raw mut second[1].0[3]).write_volatile(0);
    }
    order();
    refresh(controller, Refresh::FirstStageBacking);
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);
    endpoint.source.stop().unwrap();
    unsafe {
        (&raw mut second[1].0[3]).write_volatile(
            profile
                .leaf(physical(&first[2]), Access::ReadWrite)
                .unwrap(),
        )
    };
    order();
    refresh(controller, Refresh::FirstStageBacking);
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);

    // Keep the IOVA, guest address of the table, root and both hardware
    // tags unchanged. Replace the backing with a table naming a different
    // guest data page. The previous table and both data pages stay pinned.
    endpoint.source.stop().unwrap();
    let new_table = unsafe { &mut *(&raw mut NEW_TABLE) };
    let new_data = &raw mut NEW_DATA;
    let new_word = new_data.cast::<u32>();
    new_table.0[1] = guest(5).leaf(Access::ReadWrite);
    unsafe {
        (&raw mut second[1].0[5])
            .write_volatile(profile.leaf(physical(new_data), Access::ReadWrite).unwrap());
        (&raw mut second[1].0[3]).write_volatile(
            profile
                .leaf(physical(new_table), Access::ReadWrite)
                .unwrap(),
        );
        new_word.write_volatile(0);
        word.write_volatile(TAG);
    }
    order();
    let change =
        unsafe { BindingControl::begin_refresh(controller, original, Refresh::FirstStageBacking) }
            .unwrap();
    // The original maintenance command owns the queue across both fences.
    assert!(matches!(
        controller.observe_change(change),
        BindingProgress::Pending
    ));
    assert_eq!(controller.unsettled_change(), Some(change));
    assert!(matches!(
        unsafe { controller.begin_refresh(original, Refresh::FirstStage) },
        Err(iommu::Error::Busy)
    ));
    binding::settle(controller, change);
    unsafe { endpoint.source.enable() }.unwrap();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, TAG);
    assert_eq!(unsafe { new_word.read_volatile() }, !TAG);

    endpoint.source.stop().unwrap();
    unsafe { binding::retire(controller, original, |_| {}) };
    unsafe {
        word.write_volatile(0);
        new_word.write_volatile(0);
        endpoint.source.enable().unwrap();
    }
    order();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);
    assert_eq!(unsafe { new_word.read_volatile() }, 0);
    boot_diagnostic::write(
        "PASS riscv-iommu nested=sv39-sv39x4 first-table-reads=3 independent-rights=2 withdrawn=1\n",
    );
    boot_diagnostic::write(
        "PASS iommu-nested-backing same-iova=1 same-tags=1 old-untouched=1 new-written=1 withdrawn=2\n",
    );
}
