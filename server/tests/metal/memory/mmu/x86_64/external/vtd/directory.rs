use super::{Error, Format, Sequence, Storage, Table, Visibility};
use limen_treaty::model::PhysicalAddress;

#[test]
fn directory_admission_and_changed_entry_preserve_the_original_pages() {
    let format = Format {
        visibility: Visibility { line: 64 },
        domain_limit: 16,
        address_mask: ((1u64 << 48) - 1) & !0xfff,
    };
    let mut root = Table::EMPTY;
    let mut contexts = Table::EMPTY;
    let mut bindings = [None];
    let mut sequence = Sequence::FRESH;
    let mut storage = Storage {
        bus: 0,
        root: (&mut root, PhysicalAddress::new(0x8000)),
        contexts: (&mut contexts, PhysicalAddress::new(0x9000)),
        bindings: &mut bindings,
        sequence: &mut sequence,
    };
    assert_eq!(storage.validate(format), Ok(()));
    assert!(storage.contains_root(PhysicalAddress::new(0x8000)));
    assert!(storage.contains_root(PhysicalAddress::new(0x9000)));
    assert!(!storage.contains_root(PhysicalAddress::new(0xa000)));
    assert_eq!(format.root_entry(storage.contexts.1), Some([0x9001, 0]));
    assert_eq!(
        format.context_entry(PhysicalAddress::new(0xa000), 1),
        Some([0xa001, 0x101])
    );
    for domain in [0, 16] {
        assert_eq!(
            format.context_entry(PhysicalAddress::new(0xa000), domain),
            None
        );
    }
    assert!(storage.context_vacant(0x30));
    storage.contexts.0.0[0x30] = [0xb001, 0x101];
    assert_eq!(storage.validate(format), Err(Error::Occupied));
    assert!(!storage.context_vacant(0x30));
    assert!(!storage.withdraw_context(0x30, Some([0xa001, 0x101]), &Visibility { line: 64 },));
    assert_eq!(storage.contexts.0.0[0x30], [0xb001, 0x101]);
    assert_eq!(storage.contexts.0.0[0x31], [0; 2]);
    assert_eq!(size_of::<Table>(), 4096);
    assert_eq!(align_of::<Table>(), 4096);
}
