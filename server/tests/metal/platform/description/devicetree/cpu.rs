//! Common CPU binding regressions through both actual ISA consumers.

use super::{DeviceTree, Error, Fixture};
use limen_server::metal::platform::description::treaty::devicetree::Node;
use limen_server::metal::processor::description::{
    aarch64::cpu::Aarch64Cpus, cpu::Cpu, riscv64::cpu::RiscvCpus,
};

fn scope(cells: u32, sizes: u32) -> Fixture {
    let mut fixture = Fixture::root();
    fixture.node(b"cpus");
    fixture.cells(b"#address-cells", &[cells]);
    fixture.cells(b"#size-cells", &[sizes]);
    fixture
}

fn cpu(fixture: &mut Fixture, name: &[u8], register: &[u32]) {
    fixture.node(name);
    fixture.property(b"device_type", b"cpu\0");
    fixture.cells(b"reg", register);
    fixture.end();
}

#[test]
fn cpu_binding_preserves_sparse_identity_and_direct_child_scope() {
    for (cells, reg, id) in [
        (1, [0, 7].as_slice(), 7),
        (2, [1, 7].as_slice(), 0x1_0000_0007),
    ] {
        let mut fixture = scope(cells, 0);
        let register = if cells == 1 { &reg[1..] } else { reg };
        cpu(&mut fixture, b"cpu@7", register);
        fixture.node(b"cpu-map");
        // The nested CPU-looking node is not a direct CPU child.
        fixture.node(b"cpu@1");
        fixture.end();
        fixture.end();
        fixture.end();
        let bytes = fixture.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        let arm = Aarch64Cpus::read(&tree).unwrap().unwrap();
        let riscv = RiscvCpus::read(&tree).unwrap().unwrap();
        let candidate: Cpu<Node<'_, '_>> = arm.candidates().next().unwrap();
        let hart: Cpu<Node<'_, '_>> = riscv.candidates().next().unwrap();
        assert_eq!(arm.candidates().count(), 1);
        assert_eq!(riscv.candidates().count(), 1);
        assert_eq!(candidate.id(), id);
        assert_eq!(candidate.id(), hart.id());
        assert_eq!(arm.source(), riscv.source());
        assert_eq!(arm.cpu(id).unwrap().source(), candidate.source());
        assert_eq!(riscv.cpu(id).unwrap().source(), hart.source());
        assert!(arm.cpu(0).is_none());
        assert_eq!(candidate.source(), hart.source());
        assert_eq!(candidate.enabled(), hart.enabled());
        assert!(riscv.cpu(0).is_none());
    }
}

#[test]
fn cpu_binding_rejects_the_same_invalid_geometry_and_siblings() {
    for (address, size) in [(0, 0), (3, 0), (1, 1), (2, 1)] {
        let mut fixture = scope(address, size);
        fixture.end();
        let bytes = fixture.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        assert_eq!(Aarch64Cpus::read(&tree).err(), Some(Error::Unsupported));
        assert_eq!(RiscvCpus::read(&tree).err(), Some(Error::Unsupported));
    }

    for error in [Error::Format, Error::Missing, Error::Conflict] {
        let mut fixture = scope(1, 0);
        cpu(&mut fixture, b"cpu@0", &[0]);
        fixture.node(if error == Error::Format {
            b"cpu"
        } else {
            b"cpu@1"
        });
        if error != Error::Format {
            fixture.property(b"device_type", b"cpu\0");
        }
        if error == Error::Conflict {
            fixture.cells(b"reg", &[0]);
        }
        fixture.end();
        fixture.end();
        let bytes = fixture.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        assert_eq!(Aarch64Cpus::read(&tree).err(), Some(error));
        assert_eq!(RiscvCpus::read(&tree).err(), Some(error));
    }
}

#[test]
fn cpu_binding_counts_only_direct_cpus_and_preserves_native_capacity() {
    for count in [64, 65, 256, 257] {
        let mut fixture = scope(1, 0);
        for id in 0..count {
            let name = format!("cpu@{id:x}");
            cpu(&mut fixture, name.as_bytes(), &[id]);
        }
        fixture.node(b"cpu-map");
        fixture.node(b"cpu@0");
        fixture.end();
        fixture.end();
        fixture.end();
        let bytes = fixture.finish();
        let tree = DeviceTree::new(&bytes).unwrap();
        match Aarch64Cpus::read(&tree) {
            Ok(Some(scope)) => {
                assert!(count <= 64);
                assert_eq!(scope.candidates().count(), count as usize);
            }
            Err(Error::Capacity) => assert!(count > 64),
            _ => panic!("unexpected Arm CPU description result"),
        }
        match RiscvCpus::read(&tree) {
            Ok(Some(scope)) => {
                assert!(count <= 256);
                assert_eq!(scope.cpu(0).unwrap().id(), 0);
                assert_eq!(scope.candidates().count(), count as usize);
            }
            Err(Error::Capacity) => assert!(count > 256),
            _ => panic!("unexpected RISC-V CPU description result"),
        }
    }
}
