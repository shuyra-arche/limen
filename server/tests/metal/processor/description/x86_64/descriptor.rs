use super::*;

#[test]
fn native_gate_encodes_one_entry_for_terminal_and_runtime() {
    let address = 0xfedc_ba98_7654_3210usize;
    for ist in 0..=7 {
        let gate = Gate::interrupt(address, 0x38, ist);
        assert_eq!({ gate.offset_low }, 0x3210);
        assert_eq!({ gate.offset_middle }, 0x7654);
        assert_eq!({ gate.offset_high }, 0xfedc_ba98);
        assert_eq!({ gate.selector }, 0x38);
        assert_eq!({ gate.ist }, ist);
        assert_eq!({ gate.attributes }, 0x8e);
        assert_eq!({ gate.reserved }, 0);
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
    assert_eq!({ tss.interrupt }, [1, 2, 3, 4, 5, 6, 7]);
    assert_eq!({ tss.privilege }, [0; 3]);
    assert_eq!({ tss.io_map }, 104);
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
