//! Native visibility of already admitted Normal RAM.

/// Writer-side visibility of initialized code in one admitted RAM domain.
///
/// # Safety
/// Cover the entire supplied range and order its writes before publication.
/// A fence alone requires a platform guarantee that the instruction side can
/// see these data after local synchronization. Otherwise clean the range to
/// the required visibility point. Each executing processor still owes its
/// own instruction synchronization. Do not read any byte as an initialized
/// value or retain the pointer. A mapped extent may contain unused storage.
pub unsafe trait InstructionPublication {
    /// # Safety
    /// The range is pinned Normal RAM in the admitted domain,
    /// exclusively held by the writer until this operation completes.
    unsafe fn publish(start: *const u8, bytes: usize);
}

/// Code and device-walker publication for an admitted RAM domain.
///
/// An Image may bind both operations with `limen_cache_publication!`; its
/// executable RAM writer uses `instructions` through the blanket adapter.
/// Native callers can select this contract directly. The Image binding does
/// not redirect those calls or establish their RAM-domain admission.
///
/// # Safety
/// Complete real maintenance to the stated point in the advertised domain.
/// The caller supplies pinned Normal RAM with conflicting writers excluded
/// for the full extent. Instruction publication must not inspect byte values
/// or retain the range. Only initialized bytes may subsequently execute.
pub unsafe trait Publication {
    /// # Safety
    /// The admitted processor may publish this RAM for subsequent fetch.
    unsafe fn instructions(start: *const u8, bytes: usize);

    /// # Safety
    /// The admitted processor may publish this RAM to the device walker.
    unsafe fn device(start: *const u8, bytes: usize);
}

// Existing full cache providers already implement the writer operation.
unsafe impl<P: Publication> InstructionPublication for P {
    unsafe fn publish(start: *const u8, bytes: usize) {
        unsafe { P::instructions(start, bytes) };
    }
}

/// Two publication operations selected from the same provider.
///
/// This immutable table retains no mapping or admission. Each caller still
/// owes the selected operation's RAM conditions and visibility point.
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
