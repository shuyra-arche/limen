//! Goldfish RTC alarm fixture, used only on the declared QEMU virt platform.

use limen_server::metal::memory::access::treaty::register::RegisterWindow;

const RTC_TIME_LOW: usize = 0x00;
const RTC_TIME_HIGH: usize = 0x04;
const RTC_ALARM_LOW: usize = 0x08;
const RTC_ALARM_HIGH: usize = 0x0c;
const RTC_ENABLE: usize = 0x10;
const RTC_CLEAR_ALARM: usize = 0x14;
const RTC_CLEAR_INTERRUPT: usize = 0x1c;

fn synchronize() {
    unsafe { core::arch::asm!("fence iorw, iorw", options(nostack)) };
}

pub(super) fn clear(rtc: &mut RegisterWindow<'_>) {
    unsafe {
        rtc.write_u32(RTC_ENABLE, 0).unwrap();
        rtc.write_u32(RTC_CLEAR_ALARM, 1).unwrap();
        rtc.write_u32(RTC_CLEAR_INTERRUPT, 1).unwrap();
    }
    synchronize();
}

pub(super) fn arm(rtc: &mut RegisterWindow<'_>, delay: u64) {
    unsafe {
        let low = rtc.read_u32(RTC_TIME_LOW).unwrap();
        let high = rtc.read_u32(RTC_TIME_HIGH).unwrap();
        let target = ((u64::from(high) << 32) | u64::from(low)).wrapping_add(delay);
        rtc.write_u32(RTC_ALARM_HIGH, (target >> 32) as u32)
            .unwrap();
        rtc.write_u32(RTC_ALARM_LOW, target as u32).unwrap();
        rtc.write_u32(RTC_ENABLE, 1).unwrap();
    }
    synchronize();
}
