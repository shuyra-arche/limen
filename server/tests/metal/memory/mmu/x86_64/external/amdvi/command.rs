use super::Command;
use limen_treaty::model::PhysicalAddress;

#[test]
fn original_command_forms_preserve_native_words() {
    for requester in [0, 1, u16::MAX] {
        assert_eq!(
            Command::InvalidateDevice(requester).words(),
            [(2 << 60) | u64::from(requester), 0]
        );
    }
    assert_eq!(Command::InvalidateAll.words(), [8 << 60, 0]);
    assert_eq!(
        Command::CompletionStore {
            address: PhysicalAddress::new(0x8000),
            number: u64::MAX,
        }
        .words(),
        [(1 << 60) | 0x8005, u64::MAX]
    );
}
