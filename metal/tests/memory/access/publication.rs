//! The image binding must receive the mapped subrange even on a Host build.
//! This records dispatch and coordinates only, without fetching machine code.
use core::{
    mem::MaybeUninit,
    sync::atomic::{AtomicUsize, Ordering::SeqCst, fence},
};
use metal::{
    memory::{access::treaty::ram::MappedRange, cache::InstructionPublication},
    model::{ByteLength, PhysicalAddress},
};

struct Writer;
static START: AtomicUsize = AtomicUsize::new(0);
static LENGTH: AtomicUsize = AtomicUsize::new(0);

unsafe impl InstructionPublication for Writer {
    unsafe fn publish(start: *const u8, bytes: usize) {
        fence(SeqCst);
        assert_eq!(START.swap(start.addr(), SeqCst), 0);
        LENGTH.store(bytes, SeqCst);
    }
}

metal::memory::access::assembly::limen_instruction_publication!(Writer);

#[test]
fn writer_receives_exact_virtual_extent_before_the_mapping_is_released() {
    let mut bytes = [MaybeUninit::new(0x5a); 32];
    let expected = bytes.as_ptr().addr() + 7;
    let range = PhysicalAddress::new(0x2000)
        .range(ByteLength::new(32))
        .unwrap();
    let mapping = unsafe { MappedRange::new(range, &mut bytes) }.unwrap();
    let (mapping, _) = mapping.split(ByteLength::new(u64::MAX)).err().unwrap();
    assert_eq!(mapping.physical(), range);
    assert_eq!(START.load(SeqCst), 0);
    let (_, suffix) = mapping.split(ByteLength::new(7)).ok().unwrap();
    let (mut code, _) = suffix.split(ByteLength::new(19)).ok().unwrap();
    code.publish_image();
    assert_eq!(START.load(SeqCst), expected);
    assert_eq!(LENGTH.load(SeqCst), 19);
    assert_eq!(code.bytes().as_ptr().addr(), expected);
}
