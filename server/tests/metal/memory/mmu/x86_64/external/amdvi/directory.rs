use super::{Context, DENY, Error, Table};
use limen_treaty::model::PhysicalAddress;
use std::boxed::Box;

#[test]
fn directory_publishes_and_denies_only_the_selected_requester() {
    let mut table = Box::<Table>::new_uninit();
    unsafe { table.as_mut_ptr().write_bytes(0, 1) };
    let mut table = unsafe { table.assume_init() };
    table.reset_denied();
    let context = Context {
        requester: u16::MAX,
        domain: 9,
        root: PhysicalAddress::new(0x1000),
        levels: 1,
    };
    let entry = context.device_entry().unwrap();
    assert_eq!(entry.0, [0x1000 | (1 << 9) | 3 | (3 << 61), 9, 0, 0]);
    assert!(matches!(
        Context {
            domain: 0,
            ..context
        }
        .device_entry(),
        Err(Error::Address)
    ));
    table.publish(context.requester, entry);
    assert_eq!(table.0[65535], [0x1000 | (1 << 9) | 3 | (3 << 61), 9, 0, 0]);
    assert_eq!(table.0[65534], DENY);
    table.deny(context.requester);
    assert!(table.is_denied(context.requester));
    assert_eq!(size_of::<Table>(), 2 * 1024 * 1024);
    assert_eq!(align_of::<Table>(), 4096);
}
