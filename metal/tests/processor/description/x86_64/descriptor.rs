use super::*;

#[test]
fn native_gate_encodes_one_entry_for_terminal_and_runtime() {
    let address = 0xfedc_ba98_7654_3210usize;
    for ist in 0..=7 {
        let gate = Gate::interrupt(address, 0x38, ist);
        // The packed machine representation has no padding.
        let bytes: [u8; 16] = unsafe { core::mem::transmute(gate) };
        assert_eq!(
            bytes,
            [
                0x10, 0x32, 0x38, 0, ist, 0x8e, 0x54, 0x76, 0x98, 0xba, 0xdc, 0xfe, 0, 0, 0, 0
            ],
        );
    }
    assert_eq!(IDT_ENTRIES * size_of::<Gate>(), 4096);
}

#[test]
fn task_descriptor_encodes_original_address_and_tss_extent() {
    let address = 0x0000_1234_abcd_9870usize;
    let [low, high] = task_descriptor(address);
    assert_eq!(low & 0xffff, 103);
    assert_eq!((low >> 16) & 0x00ff_ffff, 0xcd9870);
    assert_eq!((low >> 40) & 0xff, 0x89);
    assert_eq!(low >> 56, 0xab);
    assert_eq!(high, 0x1234);
    let tss = TaskState::kernel([1, 2, 3, 4, 5, 6, 7]);
    // The packed native TSS has no padding bytes.
    let bytes: [u8; 104] = unsafe { core::mem::transmute(tss) };
    for (index, slot) in bytes[36..92].chunks_exact(8).enumerate() {
        assert_eq!(
            u64::from_le_bytes(slot.try_into().unwrap()),
            index as u64 + 1
        );
    }
    assert_eq!(bytes[4..28], [0; 24]);
    assert_eq!(u16::from_le_bytes(bytes[102..].try_into().unwrap()), 104);
    let descriptor = Descriptor {
        limit: 0xfff,
        base: address,
    };
    assert_eq!({ descriptor.base }, address);
    assert_eq!({ descriptor.limit }, 0xfff);
    assert_eq!(size_of::<Descriptor>(), 10);
}

#[test]
fn long_kernel_code_rejects_wrong_privilege_and_mode() {
    let code = (1 << 47) | (1 << 44) | (1 << 43) | (1 << 53);
    assert!(long_kernel_code(code));
    for bit in [47, 44, 43, 53, 45, 46, 54] {
        assert!(!long_kernel_code(code ^ (1 << bit)));
    }
}
