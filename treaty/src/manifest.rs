//! The Manifest v2 wire header used when an image discloses no platform
//! descriptions or device capabilities.

/// A complete description-free Manifest v2. The enclosing page is cleared
/// and made read-only by the trusted publisher before handing it to User.
pub const EMPTY: [u8; 32] = [
    b'S', b'H', b'Y', b'R', b'M', b'N', b'F', 0, 2, 0, 32, 0, 32, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0,
];
