//! Native visibility of already admitted Normal RAM.

/// Image-selected data-cache publication operations.
///
/// # Safety
/// Complete real maintenance to the stated point in the advertised domain.
/// The caller supplies pinned, initialized Normal RAM with conflicting writers
/// excluded for the full extent.
pub unsafe trait Publication {
    /// # Safety
    /// The admitted processor may publish this RAM for subsequent fetch.
    unsafe fn instructions(start: *const u8, bytes: usize);

    /// # Safety
    /// The admitted processor may publish this RAM to the device walker.
    unsafe fn device(start: *const u8, bytes: usize);
}

pub struct PublicationSet {
    instructions: unsafe fn(*const u8, usize),
    device: unsafe fn(*const u8, usize),
}

impl PublicationSet {
    pub const fn new<P: Publication>() -> Self {
        Self {
            instructions: P::instructions,
            device: P::device,
        }
    }

    /// # Safety
    /// Meet the admitted RAM conditions of `Publication::instructions`.
    pub unsafe fn instructions(&self, start: *const u8, bytes: usize) {
        unsafe { (self.instructions)(start, bytes) };
    }

    /// # Safety
    /// Meet the admitted RAM conditions of `Publication::device`.
    pub unsafe fn device(&self, start: *const u8, bytes: usize) {
        unsafe { (self.device)(start, bytes) };
    }
}
