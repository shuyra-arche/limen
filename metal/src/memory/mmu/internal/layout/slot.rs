//! A slot is virtual. Each supplied object has its own backing, including
//! the pages covering any native tail at the exact initial stack pointer.
use super::{Error, Pages, Q, align};
use crate::processor::{ProcessorId, treaty::stack};
use core::alloc::Layout;

pub const WIDTH: u64 = 256 * 1024;

#[derive(Clone, Copy, Debug)]
pub struct Material {
    pub physical: u64,
    pub layout: Layout,
    pub guard: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Stack {
    pub physical: u64,
    pub alignment: u64,
    pub tail: Layout,
}

#[derive(Clone, Copy, Debug)]
pub struct Processor<'a> {
    pub id: ProcessorId,
    pub header: Material,
    /// Dispatcher stack for this slot, including the boot processor.
    pub minor: Stack,
    pub trap: Stack,
    pub panic: Stack,
    pub native: &'a [Material],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Position {
    pub start: u64,
    pub end: u128,
    pub guard: Option<Pages>,
    pub mapped: Pages,
    pub physical: u64,
}

struct Cursor(u128);

impl Cursor {
    fn place(
        &mut self,
        physical: u64,
        bytes: usize,
        alignment: u64,
        guard: bool,
        tail: Layout,
    ) -> Result<Position, Error> {
        if bytes == 0
            || !alignment.is_power_of_two()
            || alignment > WIDTH
            || tail.align() > WIDTH as usize
        {
            return Err(Error::Alignment);
        }
        let start = align(self.0 + if guard { Q } else { 0 }, alignment.max(Q as u64))?;
        let end = start + bytes as u128;
        if !end.is_multiple_of(tail.align() as u128) {
            return Err(Error::Alignment);
        }
        self.0 = align(end + tail.size() as u128, Q as u64)?;
        Ok(Position {
            start: start as u64,
            end,
            guard: if guard {
                Some(Pages::new((start - Q) as u64, start)?)
            } else {
                None
            },
            mapped: Pages::new(start as u64, self.0)?,
            physical,
        })
    }

    fn material(&mut self, m: Material) -> Result<Position, Error> {
        self.place(
            m.physical,
            m.layout.size(),
            m.layout.align() as u64,
            m.guard,
            Layout::new::<()>(),
        )
    }

    fn stack(&mut self, s: Stack, bytes: usize) -> Result<Position, Error> {
        let p = self.place(s.physical, bytes, s.alignment, true, s.tail)?;
        // The actual initial SP must fit a register, even in the last slot.
        if p.end > u64::MAX as u128 {
            return Err(Error::Capacity);
        }
        Ok(p)
    }
}

impl Processor<'_> {
    /// Visit the header, dispatcher, trap and panic stacks, then native materials.
    /// The callback only receives mapped page coverage, never a guard.
    pub(super) fn pack(
        &self,
        base: u64,
        mut visit: impl FnMut(Position) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let mut cursor = Cursor(base.into());
        visit(cursor.material(self.header)?)?;
        visit(cursor.stack(self.minor, stack::DISPATCHER)?)?;
        visit(cursor.stack(self.trap, stack::TRAP)?)?;
        visit(cursor.stack(self.panic, stack::PANIC)?)?;
        for &m in self.native {
            visit(cursor.material(m)?)?;
        }
        if cursor.0 > u128::from(base) + u128::from(WIDTH) {
            return Err(Error::Capacity);
        }
        Ok(())
    }
}
