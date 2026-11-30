use super::{Controller, Page, binding, boot_diagnostic, iommu, order, pci, physical};
use iommu::{
    Context, Refresh,
    translation::{Access, GuestPage, Roots},
};
use limen_server::metal::memory::mmu::treaty::BindingControl;

#[repr(align(16384))]
struct WideRoot([u64; 2048]);
static mut ROOT: WideRoot = WideRoot([0; 2048]);
static mut SECOND: [Page; 2] = [const { Page([0; 512]) }; 2];
static mut FIRST: [Page; 3] = [const { Page([0; 512]) }; 3];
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
    let original = unsafe { binding::bind(controller, context) };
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
    unsafe { (&raw mut second[1].0[4]).write_volatile(stage_two_leaf(Access::Read)) };
    order();
    refresh(controller, Refresh::SecondStage);
    unsafe { word.write_volatile(!TAG) };
    order();
    endpoint.transfer(IOVA, false);
    unsafe { word.write_volatile(0) };
    order();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);

    // Restore the second stage alone and verify the read performed under
    // its previous read-only permission actually reached the original word.
    unsafe { (&raw mut second[1].0[4]).write_volatile(stage_two_leaf(Access::ReadWrite)) };
    order();
    refresh(controller, Refresh::SecondStage);
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);

    // The same write is independently gated by the first stage.
    unsafe {
        (&raw mut first[2].0[1]).write_volatile(guest(4).leaf(Access::Read));
        word.write_volatile(0);
    }
    order();
    refresh(controller, Refresh::FirstStage);
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);
    unsafe { (&raw mut first[2].0[1]).write_volatile(guest(4).leaf(Access::ReadWrite)) };
    order();
    refresh(controller, Refresh::FirstStage);
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);

    // A missing first-stage table backing must also deny access despite
    // both payload entries allowing writes. Flush cached translations.
    unsafe {
        word.write_volatile(0);
        (&raw mut second[1].0[3]).write_volatile(0);
    }
    order();
    refresh(controller, Refresh::FirstStage);
    refresh(controller, Refresh::SecondStage);
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);
    unsafe {
        (&raw mut second[1].0[3]).write_volatile(
            profile
                .leaf(physical(&first[2]), Access::ReadWrite)
                .unwrap(),
        )
    };
    order();
    refresh(controller, Refresh::SecondStage);
    refresh(controller, Refresh::FirstStage);
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, !TAG);

    unsafe { binding::retire(controller, original, |_| {}) };
    unsafe { word.write_volatile(0) };
    order();
    endpoint.transfer(IOVA, true);
    assert_eq!(unsafe { word.read_volatile() }, 0);
    boot_diagnostic::write(
        "PASS riscv-iommu nested=sv39-sv39x4 first-table-reads=3 independent-rights=2 withdrawn=1\n",
    );
}
