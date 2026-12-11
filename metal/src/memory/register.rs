//! Bounded native-width accesses to a device mapping.

use core::{mem::size_of, ptr};

/// Order the executing processor's memory and device accesses.
///
/// # Safety
/// The implementation must use the selected machine's device barrier and
/// order prior ordinary memory and device accesses before subsequent ones.
/// The caller still establishes the device's own completion conditions.
pub unsafe trait DeviceBarrier {
    fn synchronize();
}

/// The linked Image's device barrier.
pub struct DeviceBarrierOperation(fn());

impl DeviceBarrierOperation {
    pub const fn new<B: DeviceBarrier>() -> Self {
        Self(B::synchronize)
    }

    pub fn synchronize(&self) {
        (self.0)();
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutOfRange;

mod sealed {
    pub trait Width {}
    impl Width for u8 {}
    impl Width for u32 {}
    impl Width for u64 {}
}

/// Native register widths supported by the mapped access operations.
pub trait Width: Copy + sealed::Width {}
impl Width for u8 {}
impl Width for u32 {}
impl Width for u64 {}

/// Geometry of an address range. The caller supplies and retains access.
#[derive(Clone, Copy)]
pub struct RegisterRange {
    base: usize,
    bytes: usize,
}

impl RegisterRange {
    pub fn new(base: usize, bytes: usize) -> Result<Self, OutOfRange> {
        if base == 0 || bytes == 0 || base.checked_add(bytes).is_none() {
            return Err(OutOfRange);
        }
        Ok(Self { base, bytes })
    }

    pub const fn base(self) -> usize {
        self.base
    }

    pub fn restrict(self, offset: usize, bytes: usize) -> Result<Self, OutOfRange> {
        if offset.checked_add(bytes).ok_or(OutOfRange)? > self.bytes {
            return Err(OutOfRange);
        }
        Self::new(self.base + offset, bytes)
    }

    fn address<T: Width>(self, offset: usize) -> Result<usize, OutOfRange> {
        let width = size_of::<T>();
        if offset.checked_add(width).ok_or(OutOfRange)? > self.bytes {
            return Err(OutOfRange);
        }
        let address = self.base + offset;
        if !address.is_multiple_of(width) {
            return Err(OutOfRange);
        }
        Ok(address)
    }

    pub fn supports<T: Width>(self, offset: usize) -> bool {
        self.address::<T>(offset).is_ok()
    }

    /// # Safety
    /// Retain the actual device mapping and own the read and its effects.
    /// The register admits this width, ordering and byte interpretation.
    pub unsafe fn read<T: Width>(self, offset: usize) -> Result<T, OutOfRange> {
        let address = self.address::<T>(offset)?;
        Ok(unsafe { ptr::without_provenance::<T>(address).read_volatile() })
    }

    /// # Safety
    /// Retain the actual device mapping and own the write and its effects.
    /// The register admits this width, value and ordering.
    pub unsafe fn write<T: Width>(self, offset: usize, value: T) -> Result<(), OutOfRange> {
        let address = self.address::<T>(offset)?;
        unsafe { ptr::without_provenance_mut::<T>(address).write_volatile(value) };
        Ok(())
    }
}
