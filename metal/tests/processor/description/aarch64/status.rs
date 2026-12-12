use super::*;

#[test]
fn exception_masks_level_and_stack_remain_distinct() {
    assert_eq!(IRQ_FIQ << 6, 0xc0);
    for level in 0..4 {
        let current = CurrentEl::from_bits(level << 2);
        assert_eq!(current.bits(), level << 2);
        assert_eq!(current.el1(), level == 1);
    }
    assert!(!CurrentEl::from_bits(EL1 | 1).el1());
    for mask in 0..16 {
        let bits = (mask << 6) | 1;
        let daif = Daif::from_bits(bits);
        assert_eq!(daif.bits(), bits);
        assert_eq!(daif.irq_fiq_masked(), mask & 3 == 3);
        assert_eq!(daif.all_masked(), mask == 15);
    }
    for bits in 0..4 {
        let select = StackSelect::from_bits(bits);
        assert_eq!(select.bits(), bits);
        assert_eq!(select.uses_sp_el1(), bits == 1);
    }
    for mode in 0..32 {
        let bits = mode | DAIF_MASK | (1 << 31);
        let saved = SavedStatus::from_bits(bits);
        assert_eq!(saved.bits(), bits);
        assert_eq!(saved.el1h(), mode == 5);
    }
}
