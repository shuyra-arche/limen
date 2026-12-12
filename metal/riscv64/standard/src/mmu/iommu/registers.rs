//! Physical register access and original directory-pointer readback.

use super::{Description, Directory, Error, Profile};
use metal::memory::access::treaty::register::RegisterWindow;
#[cfg(all(
    all(target_arch = "riscv64", target_os = "none"),
    target_arch = "riscv64"
))]
use metal::memory::access::treaty::register::synchronize_device;
use metal::model::{ByteLength, PhysicalAddress, PhysicalRange};

const CAPABILITIES: usize = 0;
const CONTROL: usize = 8;
const DDTP: usize = 0x10;
const MODE: u64 = 0xf;
const BUSY: u64 = 1 << 4;
const PPN: u64 = ((1 << 44) - 1) << 10;

/// Device and coherent-memory ordering supplied by the native Hart.
pub struct DeviceOrder {
    _private: (),
}

impl DeviceOrder {
    #[cfg(all(
        all(target_arch = "riscv64", target_os = "none"),
        target_arch = "riscv64"
    ))]
    pub fn native() -> Self {
        Self { _private: () }
    }

    /// Only synthetic Host fixtures may omit the native hardware ordering.
    #[cfg(test)]
    pub(super) fn simulated() -> Self {
        Self { _private: () }
    }

    pub(super) fn fence(&self) {
        #[cfg(all(
            all(target_arch = "riscv64", target_os = "none"),
            target_arch = "riscv64"
        ))]
        synchronize_device();
        #[cfg(not(any(
            test,
            all(
                all(target_arch = "riscv64", target_os = "none"),
                target_arch = "riscv64"
            )
        )))]
        unreachable!("RISC-V IOMMU ordering requires a native riscv64 target");
    }
}

#[derive(Clone, Copy)]
pub(super) struct DirectoryWord(pub(super) u64);

impl DirectoryWord {
    pub(super) fn mode(self) -> Directory {
        Directory::decode(self.0).expect("checked directory mode")
    }

    pub(super) fn root(self) -> Option<PhysicalAddress> {
        match self.mode() {
            Directory::Off | Directory::Bare => None,
            Directory::One | Directory::Two | Directory::Three => {
                Some(PhysicalAddress::new((self.0 & PPN) << 2))
            }
        }
    }

    pub(super) fn off(self) -> Self {
        // The PPN must remain unchanged on entry to Off. Preserve WPRI fields.
        Self(self.0 & !MODE)
    }

    pub(super) fn one(self, root: PhysicalAddress, address_bits: u32) -> Result<Self, Error> {
        let address = root.get();
        if !address.is_multiple_of(4096) || address >> address_bits.min(56) != 0 {
            return Err(Error::Address);
        }
        Ok(Self((self.0 & !(PPN | MODE)) | (address >> 2) | 2))
    }

    pub(super) fn confirms(self, target: Self) -> bool {
        self.mode() == target.mode()
            && (target.mode() == Directory::Off || self.0 & PPN == target.0 & PPN)
    }
}

impl Directory {
    fn decode(word: u64) -> Result<Self, Error> {
        match word & MODE {
            0 => Ok(Self::Off),
            1 => Ok(Self::Bare),
            2 => Ok(Self::One),
            3 => Ok(Self::Two),
            4 => Ok(Self::Three),
            _ => Err(Error::Mode),
        }
    }
}

/// Owns one admitted register file and its required ordering.
pub(super) struct Registers<'a> {
    window: RegisterWindow<'a>,
    order: DeviceOrder,
    description: Description,
}

impl<'a> Registers<'a> {
    /// # Safety
    /// The window is the exclusive, actual little-endian IOMMU register
    /// mapping. All accesses and external users obey the controller contract.
    pub(super) unsafe fn admit(
        window: &'a mut RegisterWindow<'_>,
        order: DeviceOrder,
    ) -> Result<(Self, DirectoryWord), Error> {
        unsafe { Self::from_owned(window.reborrow(), order) }.map_err(|(_, error)| error)
    }

    /// Take the original exclusive window so an independent owner can hold it
    /// across calls and return it only after the selected configuration exits.
    pub(super) unsafe fn from_owned(
        mut window: RegisterWindow<'a>,
        order: DeviceOrder,
    ) -> Result<(Self, DirectoryWord), (RegisterWindow<'a>, Error)> {
        let checked = (|| {
            let caps =
                u64::from_le(unsafe { window.read_u64(CAPABILITIES) }.map_err(|_| Error::Window)?);
            // Preserve the original version rejection before accessing control.
            if !Description::version_supported(caps) {
                return Err(Error::Version);
            }
            let control =
                u32::from_le(unsafe { window.read_u32(CONTROL) }.map_err(|_| Error::Window)?);
            let description = Description::describe(caps, control)?;
            let initial = unsafe { read_directory(&mut window)? };
            Ok((description, initial))
        })();
        match checked {
            Ok((description, initial)) => Ok((
                Self {
                    window,
                    order,
                    description,
                },
                initial,
            )),
            Err(error) => Err((window, error)),
        }
    }

    #[cfg(all(target_arch = "riscv64", target_os = "none"))]
    pub(super) fn release(self) -> RegisterWindow<'a> {
        self.window
    }

    pub(super) fn profile(&self, directory: Directory) -> Profile {
        self.description.profile(directory)
    }

    pub(super) fn address_bits(&self) -> u32 {
        self.description.address_bits()
    }

    pub(super) fn scope(&self) -> PhysicalRange {
        self.window.physical()
    }

    pub(super) fn order(&self) -> &DeviceOrder {
        &self.order
    }

    pub(super) fn write_directory(&mut self, target: DirectoryWord) -> Result<(), Error> {
        self.order.fence();
        unsafe { self.window.write_u64(DDTP, target.0.to_le()) }.map_err(|_| Error::Window)
    }

    pub(super) fn observe_directory(&mut self) -> Result<DirectoryWord, Error> {
        self.order.fence();
        unsafe { read_directory(&mut self.window) }
    }

    pub(super) fn debug_window(&mut self) -> Result<RegisterWindow<'_>, Error> {
        if !self.description.debug_translation() {
            return Err(Error::Mode);
        }
        let physical = self
            .scope()
            .start()
            .advance(ByteLength::new(0x258))
            .and_then(|start| start.range(ByteLength::new(0x18)))
            .ok_or(Error::Window)?;
        self.window.subrange(physical).map_err(|_| Error::Window)
    }

    pub(super) fn queue_window(&mut self) -> (&mut RegisterWindow<'a>, &DeviceOrder) {
        (&mut self.window, &self.order)
    }
}

unsafe fn read_directory(window: &mut RegisterWindow<'_>) -> Result<DirectoryWord, Error> {
    let word = u64::from_le(unsafe { window.read_u64(DDTP) }.map_err(|_| Error::Window)?);
    if word & BUSY != 0 {
        return Err(Error::Busy);
    }
    Directory::decode(word)?;
    Ok(DirectoryWord(word))
}
