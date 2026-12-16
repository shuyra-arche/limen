//! Boot and pageable User buffers qualified in the exact continuing Unit.
use super::{Current, Error, current::Running};
const OUTPUT_LIMIT: u64 = crate::basis::unit::RETURN_WORDS as u64 * 8;
use {
    crate::{
        basis::{
            nest::{LinkId, view::BufferPosition},
            unit::UnitId,
        },
        cross::custody::internal::Binding,
        utils::sync::treaty::{TurnAccess, TurnMode, TurnPlan, TurnWorkspace},
    },
    metal::memory::mmu::{internal::BootWords, treaty::Context},
};

/// Original output appointment, not a writable borrow. A resumed
/// occupancy must separately qualify the actual copy.
#[must_use]
pub struct BootOutput {
    unit: UnitId,
    link: LinkId,
    position: &'static BootWords,
    address: u64,
}

impl Current {
    /// Copy the original two-word input under current Source authority.
    pub fn read_boot_words(&self, address: u64) -> Result<[u64; 2], Error> {
        let (source, native, _) = self.boot_word_source()?;
        if !source.accepts_input(native, address) {
            return Err(Error::Protection);
        }
        // This running Unit keeps the initial mapping live. There is no
        // suspension or exposed user reference across the native copy.
        unsafe { source.read(native) }.ok_or(Error::Protection)
    }

    /// Retain the identity of the original, fixed output position.
    pub fn prepare_boot_output(&self, address: u64) -> Result<BootOutput, Error> {
        let (position, native, link) = self.boot_word_source()?;
        if !position.accepts_output(native, address) {
            return Err(Error::Protection);
        }
        Ok(BootOutput {
            unit: self.id(),
            link,
            position,
            address,
        })
    }

    /// Requalify this Unit and exact original appointed output before copying.
    pub fn write_boot_words(&self, output: BootOutput, words: [u64; 5]) -> Result<(), Error> {
        self.write_boot_output(output, &words)
    }

    fn write_boot_output(&self, output: BootOutput, words: &[u64]) -> Result<(), Error> {
        let (source, native, link) = self.boot_word_source()?;
        if self.id() != output.unit
            || link != output.link
            || !core::ptr::eq(source, output.position)
            || !source.accepts_output(native, output.address)
        {
            return Err(Error::Protection);
        }
        unsafe { source.write_slice(native, words) }
            .then_some(())
            .ok_or(Error::Protection)
    }

    fn boot_word_source(&self) -> Result<(&'static BootWords, Context, LinkId), Error> {
        let access = self.buffer_access()?;
        let mut workspace = TurnWorkspace::<5>::new();
        let mut plan = workspace.plan();
        access.plan(&mut plan)?;
        plan.acquire(TurnMode::Slow, |held| {
            let native = access.context(held)?;
            let position = access
                .binding
                .boot_words(held)
                .map_err(|_| Error::Protection)?
                .ok_or(Error::Unsupported)?;
            access.check_owner(held)?;
            Ok((position, native, access.binding.original.id))
        })?
    }

    fn buffer_access(&self) -> Result<BufferAccess<'_>, Error> {
        let running = self.running()?;
        let binding = self.units.state.acquire(|units| {
            let (unit, _) = units.live(running.occupancy.unit())?;
            unit.memory.native().ok_or(Error::Unsupported)
        })??;
        Ok(BufferAccess {
            current: self,
            running,
            binding,
        })
    }
}

/// A candidate for one copy or preparation. Only the output position may
/// survive a suspension. Each access checks the current occupancy anew.
struct BufferAccess<'a> {
    current: &'a Current,
    running: Running<'a>,
    binding: Binding,
}

impl BufferAccess<'_> {
    fn plan(&self, plan: &mut TurnPlan<'_, '_>) -> Result<(), Error> {
        plan.insert(&self.current.units.state).expect("Unit");
        plan.insert(&self.current.room.state).expect("Room");
        self.binding.plan(plan).map_err(|_| Error::Protection)
    }

    fn context(&self, held: &mut TurnAccess<'_>) -> Result<Context, Error> {
        let native = self
            .binding
            .check_execution(held)
            .map_err(|_| Error::Protection)?;
        if Some(native) != self.running.native {
            return Err(Error::Protection);
        }
        Ok(native)
    }

    fn check_owner(&self, held: &mut TurnAccess<'_>) -> Result<(), Error> {
        let occupancy = self.running.occupancy;
        let unit = occupancy.unit();
        let (units, room) = held
            .access_pair(&self.current.units.state, &self.current.room.state)
            .expect("original owners");
        room.check_continuing(occupancy)?;
        if !self.running.local.on_stack(units.stack_range(unit)?)
            || units
                .live(unit)?
                .0
                .memory
                .native()
                .map(|actual| actual.original.id)
                != Some(self.binding.original.id)
        {
            return Err(Error::Protection);
        }
        Ok(())
    }
}

pub(crate) enum UserOutput {
    Boot(BootOutput),
    Pageable(PageableOutput),
}

// A bounded reply can touch the starting page and at most one successor.
const _: () = assert!(OUTPUT_LIMIT <= metal::memory::mmu::internal::PAGE_BYTES);

pub(crate) struct PageableOutput {
    link: LinkId,
    unit: UnitId,
    address: u64,
    capacity: u64,
    first: BufferPosition,
    second: Option<BufferPosition>,
}

impl Current {
    /// Capture each word once under the original appointment or bounded View.
    pub(crate) fn read_user_buffer<const N: usize>(&self, address: u64) -> Result<[u64; N], Error> {
        match self.boot_word_source() {
            Ok((source, native, _)) if source.accepts_input(native, address) => {
                // The appointment must cover the entire capture.
                unsafe { source.read_input(native) }.ok_or(Error::Protection)
            }
            Ok(_) | Err(Error::Protection | Error::Unsupported) => {
                self.read_mapped_request(address)
            }
            Err(error) => Err(error),
        }
    }

    fn read_mapped_request<const N: usize>(&self, address: u64) -> Result<[u64; N], Error> {
        let mut input = [0; N];
        self.read_mapped_words(address, &mut input)?;
        Ok(input)
    }

    pub(crate) fn read_mapped_words(&self, address: u64, input: &mut [u64]) -> Result<(), Error> {
        let mut link = None;
        let mut previous = None;
        let mut position = None;
        for (index, word) in input.iter_mut().enumerate() {
            let cursor = address
                .checked_add(index as u64 * 8)
                .ok_or(Error::Protection)?;
            if previous != Some(page(cursor)) {
                position = None;
            }
            let (original, view_position, value) =
                self.buffer_word(cursor, BufferWord::Read, link, position)?;
            link = Some(original);
            position = Some(view_position);
            previous = Some(page(cursor));
            *word = value;
        }
        Ok(())
    }

    pub(crate) fn prepare_user_output(
        &self,
        address: u64,
        capacity: u64,
    ) -> Result<UserOutput, Error> {
        match self.prepare_boot_output(address) {
            Ok(output) => Ok(UserOutput::Boot(output)),
            Err(Error::Protection | Error::Unsupported) => {
                if capacity == 0 || capacity > OUTPUT_LIMIT || !capacity.is_multiple_of(8) {
                    return Err(Error::Protection);
                }
                let (link, first, _) =
                    self.buffer_word(address, BufferWord::Prepare, None, None)?;
                let last = address.checked_add(capacity - 8).ok_or(Error::Protection)?;
                let second = if page(last) != page(address) {
                    Some(
                        self.buffer_word(last, BufferWord::Prepare, Some(link), None)?
                            .1,
                    )
                } else {
                    None
                };
                Ok(UserOutput::Pageable(PageableOutput {
                    link,
                    unit: self.id(),
                    address,
                    capacity,
                    first,
                    second,
                }))
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn write_user_output(&self, output: UserOutput, words: &[u64]) -> Result<(), Error> {
        match output {
            UserOutput::Boot(output) => self.write_boot_output(output, words),
            UserOutput::Pageable(output) => {
                if self.id() != output.unit
                    || words.is_empty()
                    || words.len() as u64 > output.capacity / 8
                {
                    return Err(Error::Protection);
                }
                for (index, word) in words.iter().copied().enumerate() {
                    let address = output.address + index as u64 * 8;
                    let position = if page(address) == page(output.address) {
                        output.first
                    } else {
                        output.second.ok_or(Error::Protection)?
                    };
                    self.buffer_word(
                        address,
                        BufferWord::Write(word),
                        Some(output.link),
                        Some(position),
                    )?;
                }
                Ok(())
            }
        }
    }
}

fn page(address: u64) -> u64 {
    address / metal::memory::mmu::internal::PAGE_BYTES
}

enum BufferWord {
    Read,
    Prepare,
    Write(u64),
}

impl Current {
    #[inline(never)]
    fn buffer_word(
        &self,
        address: u64,
        operation: BufferWord,
        expected_link: Option<LinkId>,
        expected: Option<BufferPosition>,
    ) -> Result<(LinkId, BufferPosition, u64), Error> {
        use limen_treaty::model::NestAddress;
        use {
            crate::basis::{
                cell::Rights,
                nest::view::{VIEW_PINS, VIEW_TURNS},
            },
            metal::memory::mmu::internal::{copy_view_word, user_buffer_word},
        };

        if !user_buffer_word(address) {
            return Err(Error::Protection);
        }
        let address = NestAddress::new(address);
        let access = self.buffer_access()?;
        let link = access.binding.original.id;
        if expected_link.is_some_and(|original| original != link) {
            return Err(Error::Protection);
        }
        let view = access
            .binding
            .logical
            .buffer_view(address)
            .map_err(|_| Error::Protection)?;
        let mut work = TurnWorkspace::<{ VIEW_TURNS + 4 }>::new();
        let mut pins = [const { None }; VIEW_PINS];
        let mut plan = work.plan_with_pins(&mut pins);
        access.plan(&mut plan)?;
        view.plan(&mut plan).map_err(|_| Error::Protection)?;

        plan.acquire(TurnMode::Slow, |held| {
            let native = access.context(held)?;
            access.check_owner(held)?;
            let rights = match operation {
                BufferWord::Read => Rights::READ,
                BufferWord::Prepare | BufferWord::Write(_) => Rights::READ_WRITE,
            };
            let (position, word) = view
                .with_buffer_word(
                    access.binding.logical,
                    access.running.occupancy.unit(),
                    held,
                    address,
                    rights,
                    expected,
                    || {
                        // The joined View and Cell access remain protected for this
                        // one load or store. Preparation never touches User memory.
                        match operation {
                            BufferWord::Prepare => Some(0),
                            BufferWord::Read => unsafe {
                                copy_view_word(native, address.get(), None)
                            },
                            BufferWord::Write(word) => unsafe {
                                copy_view_word(native, address.get(), Some(word))
                            },
                        }
                    },
                )
                .map_err(|_| Error::Protection)?;
            Ok((link, position, word.ok_or(Error::Protection)?))
        })?
    }
}
