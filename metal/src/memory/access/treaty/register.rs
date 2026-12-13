//! A device mapping is not ordinary Rust byte storage.

use crate::memory::register::RegisterRange;
use crate::model::{Alignment, ByteLength, InternalAddress, PhysicalRange};
use core::marker::PhantomData;

#[doc(hidden)]
pub use crate::memory::register::DeviceBarrierOperation;

/// Order accesses through the original Image binding. This cannot
/// acknowledge a controller write or publish a cacheable descriptor.
pub fn synchronize_device() {
    unsafe extern "Rust" {
        safe static LIMEN_DEVICE_BARRIER: DeviceBarrierOperation;
    }
    LIMEN_DEVICE_BARRIER.synchronize();
}

/// Ordering already selected by the linked image. This value grants no
/// mapping, register permission, cache maintenance, or device completion.
#[derive(Clone, Copy)]
pub struct Barrier(());

impl Barrier {
    #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
    pub const fn native() -> Self {
        Self(())
    }

    pub fn synchronize(self) {
        synchronize_device()
    }
}

/// Select the linked Image's device barrier.
#[macro_export]
macro_rules! limen_device_barrier {
    ($barrier:ty) => {
        #[unsafe(no_mangle)]
        static LIMEN_DEVICE_BARRIER:
            $crate::memory::access::treaty::register::DeviceBarrierOperation =
            $crate::memory::access::treaty::register::DeviceBarrierOperation::new::<$barrier>();
    };
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    Range,
}

/// Actual mapping retention supplied by the owner of a removable mapping.
/// Borrowing a window keeps that original retention in place.
#[must_use]
pub struct RegisterMapping<R> {
    extent: Extent,
    retention: R,
    local: PhantomData<*mut ()>,
}

impl<R> RegisterMapping<R> {
    /// # Safety
    /// The retention must own the actual mapping of this region, including
    /// its backing, device attributes and permissions. No outside action may
    /// withdraw, replace or independently grant overlapping register access
    /// while retention is held. The controller must settle device effects
    /// before the caller relinquishes the retained mapping.
    pub unsafe fn admit(
        physical: PhysicalRange,
        base: InternalAddress,
        retention: R,
    ) -> Result<Self, (R, Error)> {
        match Extent::checked(physical, base) {
            Ok(extent) => Ok(Self {
                extent,
                retention,
                local: PhantomData,
            }),
            Err(error) => Err((retention, error)),
        }
    }

    pub fn window(&mut self) -> RegisterWindow<'_> {
        RegisterWindow::from_extent(self.extent)
    }

    /// Return the original retention after every window borrow has ended.
    pub fn into_retention(self) -> R {
        self.retention
    }
}

#[derive(Clone, Copy)]
struct Extent {
    physical: PhysicalRange,
    registers: RegisterRange,
}

impl Extent {
    fn checked(physical: PhysicalRange, base: InternalAddress) -> Result<Self, Error> {
        let length = physical.length().as_usize().ok_or(Error::Range)?;
        let base = usize::try_from(base.get()).map_err(|_| Error::Range)?;
        let registers = RegisterRange::new(base, length).map_err(|_| Error::Range)?;
        Ok(Self {
            physical,
            registers,
        })
    }

    fn restrict(self, part: PhysicalRange) -> Result<Self, Error> {
        if !self.physical.covers(part) {
            return Err(Error::Range);
        }
        let displacement = part
            .start()
            .distance(self.physical.start())
            .and_then(|length| length.as_usize())
            .ok_or(Error::Range)?;
        let bytes = part.length().as_usize().ok_or(Error::Range)?;
        let registers = self
            .registers
            .restrict(displacement, bytes)
            .map_err(|_| Error::Range)?;
        Ok(Self {
            physical: part,
            registers,
        })
    }
}

/// A checked exclusive view of device registers. The view never forms a RAM
/// slice. The register protocol, interconnect ordering and live device effects
/// remain the responsibility of the register's controller.
#[must_use]
pub struct RegisterWindow<'mapping> {
    extent: Extent,
    local: PhantomData<(&'mapping mut (), *mut ())>,
}

impl RegisterWindow<'static> {
    /// Admit an early, permanently resident platform device mapping.
    ///
    /// # Safety
    /// The indicated physical bytes must already be mapped in order with
    /// valid device attributes and privileged access. The trusted platform
    /// guarantees the mapping remains fixed and grants exclusive register
    /// access for every use derived from this window. A removable mapping
    /// requires a retention represented by a RegisterMapping.
    pub unsafe fn admit(physical: PhysicalRange, base: InternalAddress) -> Result<Self, Error> {
        Extent::checked(physical, base).map(Self::from_extent)
    }
}

impl<'mapping> RegisterWindow<'mapping> {
    fn from_extent(extent: Extent) -> Self {
        Self {
            extent,
            local: PhantomData,
        }
    }

    pub fn reborrow(&mut self) -> RegisterWindow<'_> {
        RegisterWindow::from_extent(self.extent)
    }

    /// Borrow a checked physical subrange without granting a second parent view.
    pub fn subrange(&mut self, physical: PhysicalRange) -> Result<RegisterWindow<'_>, Error> {
        self.extent
            .restrict(physical)
            .map(RegisterWindow::from_extent)
    }

    /// Consume the parent view and grant disjoint views with the same retention.
    /// An invalid boundary returns the original view.
    pub fn split(self, offset: ByteLength) -> Result<(Self, Self), (Self, Error)> {
        let Some((prefix, suffix)) = self
            .extent
            .physical
            .start()
            .advance(offset)
            .and_then(|at| self.extent.physical.split(at))
        else {
            return Err((self, Error::Range));
        };
        let left = self.extent.restrict(prefix).expect("left part covered");
        let right = self.extent.restrict(suffix).expect("right part covered");
        Ok((Self::from_extent(left), Self::from_extent(right)))
    }

    pub fn physical(&self) -> PhysicalRange {
        self.extent.physical
    }

    pub fn is_aligned(&self, alignment: Alignment) -> bool {
        InternalAddress::new(self.extent.registers.base() as u64).is_aligned(alignment)
    }

    /// Geometry only. Does not prove that any register permits this access.
    pub fn supports_u32(&self, offset: usize) -> bool {
        self.extent.registers.supports::<u32>(offset)
    }

    /// # Safety
    /// If geometry permits the access, the actual register must accept this
    /// width and the caller must own the read and any destructive effect.
    /// The caller supplies the device's ordering and endianness contract.
    pub unsafe fn read_u8(&mut self, offset: usize) -> Result<u8, Error> {
        unsafe { self.extent.registers.read(offset) }.map_err(|_| Error::Range)
    }

    /// # Safety
    /// If geometry permits the access, the caller owns the exact write and
    /// the device must accept this width and value. Ordering is caller-owned.
    pub unsafe fn write_u8(&mut self, offset: usize, value: u8) -> Result<(), Error> {
        unsafe { self.extent.registers.write(offset, value) }.map_err(|_| Error::Range)
    }

    /// # Safety
    /// If geometry permits the access, the actual register must accept a
    /// naturally aligned 32-bit read. The caller owns all possible effects,
    /// ordering and interpretation of the native-endian result.
    pub unsafe fn read_u32(&mut self, offset: usize) -> Result<u32, Error> {
        unsafe { self.extent.registers.read(offset) }.map_err(|_| Error::Range)
    }

    /// # Safety
    /// If geometry permits the access, the caller owns the exact write and
    /// the register accepts this native-endian width/value. The caller owns
    /// ordering, readback, and actual device completion.
    pub unsafe fn write_u32(&mut self, offset: usize, value: u32) -> Result<(), Error> {
        unsafe { self.extent.registers.write(offset, value) }.map_err(|_| Error::Range)
    }

    /// Observe a non-destructive 32-bit register without a mutable borrow.
    /// # Safety
    /// The original mapping and register must permit shared, non-destructive
    /// reads, including any interruptible reader. The caller owns the read
    /// protocol and excludes conflicting writes for the required lifetime.
    pub unsafe fn observe_u32(&self, offset: usize) -> Result<u32, Error> {
        unsafe { self.extent.registers.read(offset) }.map_err(|_| Error::Range)
    }

    /// Geometry only. Does not grant access to the register.
    pub fn supports_u64(&self, offset: usize) -> bool {
        self.extent.registers.supports::<u64>(offset)
    }

    /// # Safety
    /// The caller owns a naturally aligned 64-bit register read, its ordering
    /// and any effects. Its device endianness must be interpreted by the caller.
    pub unsafe fn read_u64(&mut self, offset: usize) -> Result<u64, Error> {
        unsafe { self.extent.registers.read(offset) }.map_err(|_| Error::Range)
    }

    /// # Safety
    /// The caller owns this naturally aligned 64-bit register write and its
    /// effects. The device must accept this width, ordering and byte order.
    pub unsafe fn write_u64(&mut self, offset: usize, value: u64) -> Result<(), Error> {
        unsafe { self.extent.registers.write(offset, value) }.map_err(|_| Error::Range)
    }
}

#[cfg(test)]
#[path = "../../../../tests/memory/access/partition.rs"]
mod tests;
