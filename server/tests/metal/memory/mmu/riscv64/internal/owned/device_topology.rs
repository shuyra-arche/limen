//! Revalidate a proposed expansion while the original EDU command is draining.
use super::{Controls, DeviceTree, RID, mapping};
use limen_server::cross::custody::external;

fn put_word(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
}

fn word(bytes: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

pub(in super::super) fn check_group_expansion(
    tree: &DeviceTree<'_>,
    controls: Controls<'_>,
    source: &external::RequesterSlot,
) {
    source
        .recheck_pair(tree, controls.host, [RID, super::PEER_RID])
        .unwrap();
    let host = tree.node(controls.host).unwrap();
    let map = host.property(b"iommu-map").unwrap().unwrap();
    assert_eq!(map.len(), 16);
    assert_eq!(word(map, 0), 0);
    let old = tree.bytes();
    let offset = map.as_ptr().addr() - old.as_ptr().addr();
    // QEMU's PCI host maps all RIDs with a single tuple. Split it in two
    // and route the next function to the same controller input as the EDU.
    // Only this copy is changed. The original live native route stays put.
    static mut CANDIDATE: [u8; 16384] = [0; 16384];
    // The boot major executes this fixture once, before any peer sees the copy.
    let candidate = unsafe { &mut (&mut *(&raw mut CANDIDATE))[..old.len() + 16] };
    let edge = offset + map.len();
    candidate[..edge].copy_from_slice(&old[..edge]);
    candidate[edge..edge + 16].copy_from_slice(map);
    candidate[edge + 16..].copy_from_slice(&old[edge..]);
    assert!(word(old, 12) as usize >= edge);
    for header_offset in [4, 12, 36] {
        put_word(candidate, header_offset, word(old, header_offset) + 16);
    }
    put_word(candidate, offset - 8, 32);
    let split = u32::from(RID) + 1;
    put_word(candidate, offset + 12, split);
    put_word(candidate, edge, split);
    put_word(candidate, edge + 8, word(map, 8) + u32::from(RID));
    put_word(candidate, edge + 12, word(map, 12) - split);
    let proposal = DeviceTree::new(candidate).unwrap();
    let pci = proposal
        .nodes()
        .find(|node| node.compatible(b"pci-host-ecam-generic") == Ok(true))
        .unwrap();
    let original = pci.pci_iommu_route(RID).unwrap().unwrap();
    let peer = pci.pci_iommu_route(RID + 1).unwrap().unwrap();
    assert_eq!(
        (original.controller, original.input),
        (peer.controller, peer.input)
    );
    assert_eq!(
        source.recheck_pair(&proposal, pci.id(), [RID, super::PEER_RID]),
        Err(mapping::Error::Scope)
    );
    assert_eq!(
        source.recheck_pair(tree, controls.host, [RID, super::PEER_RID]),
        Err(mapping::Error::Shut)
    );
}
