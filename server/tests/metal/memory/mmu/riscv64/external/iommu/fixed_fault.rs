//! Observe the two original EDU write faults after the global Off gate returns.
use super::{order, pci};
use limen_server::metal::memory::access::treaty::register::RegisterWindow;

const DDTP: usize = 0x10;
const FQB: usize = 0x28;
const FQH: usize = 0x30;
const FQT: usize = 0x34;
const FQCSR: usize = 0x4c;
const ENABLE: u32 = 1;
const ACTIVE: u32 = 1 << 16;
const BUSY: u32 = 1 << 17;
const ENTRIES: usize = 128;

#[repr(C, align(4096))]
struct FaultPage([[u64; 4]; ENTRIES]);
static mut FAULTS: FaultPage = FaultPage([[0; 4]; ENTRIES]);

fn select_queue(window: &mut RegisterWindow<'_>, enable: bool) {
    let desired = if enable { ENABLE | ACTIVE } else { 0 };
    unsafe { window.write_u32(FQCSR, if enable { ENABLE } else { 0 }) }.unwrap();
    for _ in 0..100_000 {
        order();
        let status = unsafe { window.read_u32(FQCSR) }.unwrap();
        if status & BUSY == 0 {
            assert_eq!(status, desired);
            return;
        }
    }
    panic!("fault queue did not acknowledge its control");
}

fn observe_faults(window: &mut RegisterWindow<'_>, device: u32, address: u32) {
    // The EDU RUN bit has already cleared. On virt its synchronous memory
    // transaction and the controller's writes to the coherent fault ring are done.
    order();
    assert_eq!(unsafe { window.read_u32(FQCSR) }.unwrap(), ENABLE | ACTIVE);
    let head = unsafe { window.read_u32(FQH) }.unwrap() as usize;
    let tail = unsafe { window.read_u32(FQT) }.unwrap() as usize;
    assert!(head < ENTRIES - 1);
    assert_eq!(tail, head + 1);
    order();
    let records = (&raw const FAULTS).cast::<[u64; 4]>();
    let [header, _, iotval, _] = unsafe { records.add(head).read_volatile() };
    assert_eq!(header & 0xfff, 256, "expected DMA disabled");
    assert_eq!((header >> 34) & 0x3f, 3, "expected untranslated write");
    assert_eq!((header >> 32) & 1, 0, "unexpected process identity");
    assert_eq!(header >> 40, u64::from(device));
    assert_eq!(iotval, u64::from(address));
    unsafe { window.write_u32(FQH, tail as u32) }.unwrap();
    order();
    assert_eq!(unsafe { window.read_u32(FQH) }.unwrap() as usize, tail);
}

/// The full group has been returned. Each word is its endpoint's own original
/// four-byte RAM, with contents matching that EDU's internal word in Bare.
pub(super) fn check(
    window: &mut RegisterWindow<'_>,
    endpoints: &mut [pci::Edu; 2],
    words: [*mut u32; 2],
) {
    order();
    assert_eq!(unsafe { window.read_u64(DDTP) }.unwrap() & 0x1f, 0);
    assert_eq!(unsafe { window.read_u32(FQCSR) }.unwrap(), 0);
    assert_eq!(unsafe { window.read_u32(FQH) }.unwrap(), 0);
    assert_eq!(unsafe { window.read_u32(FQT) }.unwrap(), 0);
    let original_base = unsafe { window.read_u64(FQB) }.unwrap();
    let physical = (&raw const FAULTS).addr() as u64;
    // The original Bare CPU mapping and QEMU coherent system RAM hold this
    // entire page through queue shutdown. Each architectural record has 32 bytes.
    assert_eq!(physical & 4095, 0);
    let base = (physical >> 2) | u64::from(ENTRIES.ilog2() - 1);
    unsafe { window.write_u64(FQB, base) }.unwrap();
    order();
    assert_eq!(unsafe { window.read_u64(FQB) }.unwrap(), base);
    select_queue(window, true);
    for (endpoint, word) in endpoints.iter_mut().zip(words) {
        assert!(!endpoint.source.enabled().unwrap());
        let address = u32::try_from(word.addr()).unwrap();
        let original = unsafe { word.read_volatile() };
        unsafe { word.write_volatile(!original) };
        order();
        // Only this trusted endpoint can issue. Both the attempted write and
        // its refusal cover its own four bytes, with the global DDTP still Off.
        unsafe { endpoint.source.enable() }.unwrap();
        endpoint.transfer(address, true);
        endpoint.source.stop().unwrap();
        assert!(!endpoint.source.enabled().unwrap());
        observe_faults(window, endpoint.input(), address);
        assert_eq!(unsafe { word.read_volatile() }, !original);
        unsafe { word.write_volatile(original) };
    }
    select_queue(window, false);
    // Enabling an empty queue resets both cursors. Restore the original empty
    // state before releasing the test page and the controller registers.
    select_queue(window, true);
    assert_eq!(unsafe { window.read_u32(FQH) }.unwrap(), 0);
    assert_eq!(unsafe { window.read_u32(FQT) }.unwrap(), 0);
    select_queue(window, false);
    unsafe { window.write_u64(FQB, original_base) }.unwrap();
    order();
    assert_eq!(unsafe { window.read_u64(FQB) }.unwrap(), original_base);
    assert_eq!(unsafe { window.read_u64(DDTP) }.unwrap() & 0x1f, 0);
}
