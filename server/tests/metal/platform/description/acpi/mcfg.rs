use super::{Error, FIRST, Firmware, range, table};

fn firmware(entries: &[(u64, u16, u8, u8)]) -> Firmware {
    let mut payload = vec![0; 8];
    for &(base, segment, first, last) in entries {
        payload.extend(base.to_le_bytes());
        payload.extend(segment.to_le_bytes());
        payload.extend([first, last, 0, 0, 0, 0]);
    }
    Firmware::new(vec![(FIRST, table(*b"MCFG", 1, &payload))])
}

#[test]
fn accounts_for_bus_zero_and_the_whole_function_page() {
    let fw = firmware(&[(0x8000_0000, 2, 0x10, 0x11)]);
    let acpi = fw.discover().unwrap();
    assert_eq!(
        acpi.pci_ecam_function(2, 0x11ff),
        Ok(Some(range(0x811f_f000, 0x8120_0000)))
    );
    assert_eq!(acpi.pci_ecam_function(2, 0x1200), Ok(None));
    assert_eq!(acpi.pci_ecam_function(1, 0x1100), Ok(None));
}

#[test]
fn refuses_duplicate_or_physically_aliased_functions_and_overflow() {
    let fw = firmware(&[(0x8000_0000, 0, 0, 0), (0x9000_0000, 0, 0, 1)]);
    assert_eq!(
        fw.discover().unwrap().pci_ecam_function(0, 1),
        Err(Error::DuplicateRecord)
    );
    let fw = firmware(&[(0x8000_0000, 0, 0, 0), (0x8000_0000, 1, 0, 0)]);
    assert_eq!(
        fw.discover().unwrap().pci_ecam_function(0, 1),
        Err(Error::Overlap)
    );
    let fw = firmware(&[(0xffff_ffff_fff0_0000, 0, 0, 1)]);
    assert_eq!(
        fw.discover().unwrap().pci_ecam_function(0, 1),
        Err(Error::InvalidAddress)
    );
}
