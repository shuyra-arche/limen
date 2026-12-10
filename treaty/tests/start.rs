use limen_treaty::start::{
    Description, Error, PROFILE, RouteClass, RouteDescription, Start, Workspace,
};

fn route(route: u64, receipt: u64, identity: [u64; 2]) -> RouteDescription {
    RouteDescription {
        contract: 33,
        major: 1,
        minor: 7,
        class: RouteClass::Business,
        identity,
        route,
        receipt,
    }
}

fn scratch<'a>(handles: &'a mut [u64], identities: &'a mut [[u64; 2]]) -> Workspace<'a> {
    Workspace {
        handles,
        identities,
    }
}

fn set(bytes: &mut [u8], slot: usize, value: u64) {
    bytes[slot * 8..(slot + 1) * 8].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn round_trip_preserves_wire_order_and_zero_padding() {
    let routes = [route(6, 7, [1, 0]), route(5, 8, [0, 1])];
    let original = Description {
        clock_domain: 42,
        handles: &[9, 3],
        routes: &routes,
        arguments: b"abc",
    };
    let mut output = [0xaa; 256];
    let mut handles = [0; 6];
    let mut identities = [[0; 2]; 2];
    let length = original
        .write(&mut output, scratch(&mut handles, &mut identities))
        .unwrap();
    assert_eq!(length, 216);
    assert_eq!(&output[..8], b"SHYRSTRT");
    assert_eq!(&output[24..32], &PROFILE.to_le_bytes());
    assert_eq!(&output[64..80], &[0; 16]);
    assert_eq!(&output[208..216], b"abc\0\0\0\0\0");
    assert!(output[length..].iter().all(|&byte| byte == 0xaa));
    let decoded = Start::read(&output[..length], scratch(&mut handles, &mut identities)).unwrap();
    assert_eq!(decoded.clock_domain(), 42);
    assert!(decoded.handles().eq([9, 3]));
    assert!(decoded.routes().eq(routes));
    assert_eq!(decoded.arguments(), b"abc");
}

#[test]
fn reject_invalid_or_duplicate_descriptions_without_mutating_output() {
    let duplicate = route(1, 4, [1, 0]);
    let zero = route(0, 4, [1, 0]);
    let cases = [
        ([route(4, 5, [1, 0]), route(6, 7, [1, 0])], Error::Duplicate),
        ([duplicate, route(6, 7, [0, 1])], Error::Duplicate),
        ([route(4, 4, [1, 0]), route(6, 7, [0, 1])], Error::Duplicate),
        ([zero, route(6, 7, [0, 1])], Error::Field),
        ([route(4, 5, [0, 0]), route(6, 7, [0, 1])], Error::Field),
    ];
    for (routes, error) in cases {
        let mut result = [0xaa; 256];
        let spec = Description {
            clock_domain: 1,
            handles: &[1, 2],
            routes: &routes,
            arguments: &[],
        };
        assert_eq!(
            spec.write(&mut result, scratch(&mut [0; 6], &mut [[0; 2]; 2])),
            Err(error)
        );
        assert_eq!(result, [0xaa; 256]);
    }
    let spec = Description {
        clock_domain: 1,
        handles: &[1, 1],
        routes: &[],
        arguments: &[],
    };
    assert_eq!(
        spec.write(&mut [0; 128], scratch(&mut [0; 2], &mut [])),
        Err(Error::Duplicate)
    );
}

#[test]
fn read_rejects_truncation_noncanonical_lengths_and_bad_fields() {
    let routes = [route(2, 3, [1, 2])];
    let spec = Description {
        clock_domain: 1,
        handles: &[1],
        routes: &routes,
        arguments: &[7],
    };
    let mut bytes = [0; 160];
    let length = spec
        .write(&mut bytes, scratch(&mut [0; 3], &mut [[0; 2]; 1]))
        .unwrap();
    let valid = bytes;
    assert_eq!(length, 152);
    for short in 0..length {
        assert!(Start::read(&bytes[..short], scratch(&mut [0; 3], &mut [[0; 2]; 1])).is_err());
    }
    assert_eq!(
        Start::read(&bytes, scratch(&mut [0; 3], &mut [[0; 2]; 1])).err(),
        Some(Error::Length)
    );
    assert_eq!(
        Start::read(&bytes[..length], scratch(&mut [0; 2], &mut [[0; 2]; 1])).err(),
        Some(Error::Workspace)
    );
    for (slot, value, error) in [
        (1, 1, Error::Header),
        (2, 144, Error::Length),
        (3, 14, Error::Header),
        (4, 0, Error::Field),
        (5, u64::MAX, Error::Capacity),
        (6, 33, Error::Capacity),
        (7, u64::MAX, Error::Capacity),
        (8, 1, Error::Header),
        (9, 1, Error::Header),
        (10, 3, Error::Duplicate),
        (11, 0, Error::Field),
        (12, 1 << 32, Error::Field),
        (12, 7, Error::Field),
        (13, 3, Error::Field),
    ] {
        bytes = valid;
        set(&mut bytes, slot, value);
        assert_eq!(
            Start::read(&bytes[..length], scratch(&mut [0; 3], &mut [[0; 2]; 1])).err(),
            Some(error),
            "word {slot}"
        );
    }
    bytes = valid;
    bytes[length - 1] = 4;
    assert_eq!(
        Start::read(&bytes[..length], scratch(&mut [0; 3], &mut [[0; 2]; 1])).err(),
        Some(Error::Length)
    );
}

#[test]
fn length_and_handle_capacity_are_bounded_before_publication() {
    let mut handles: Vec<u64> = (1..=16384).rev().collect();
    let mut workspace = vec![0; handles.len()];
    let spec = Description {
        clock_domain: 1,
        handles: &handles,
        routes: &[],
        arguments: &[],
    };
    let length = spec.encoded_len().unwrap();
    let mut bytes = vec![0; length];
    assert_eq!(
        spec.write(&mut bytes, scratch(&mut workspace, &mut [])),
        Ok(length)
    );
    let start = Start::read(&bytes, scratch(&mut workspace, &mut [])).unwrap();
    assert_eq!(start.handles().len(), 16384);
    assert_eq!(start.handles().next(), Some(16384));
    handles.push(16385);
    let beyond_handles = Description {
        clock_domain: 1,
        handles: &handles,
        routes: &[],
        arguments: &[],
    };
    assert_eq!(beyond_handles.encoded_len(), Err(Error::Capacity));
    let maximum = vec![0; (1 << 20) - 80 + 1];
    let largest = Description {
        clock_domain: 1,
        handles: &[],
        routes: &[],
        arguments: &maximum[..maximum.len() - 1],
    };
    assert_eq!(largest.encoded_len(), Ok(1 << 20));
    let beyond_bytes = Description {
        arguments: &maximum,
        ..largest
    };
    assert_eq!(beyond_bytes.encoded_len(), Err(Error::Capacity));
}
