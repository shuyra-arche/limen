//! The machine declaration shared by the two independent local images.
use guest::platform::Platform;

pub const PLATFORM: Platform = Platform::native(1);
