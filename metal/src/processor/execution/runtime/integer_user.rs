//! One bounded integer execution step in its original translation scope.
pub(in crate::processor) use super::super::backend::runtime::user::supports;
use super::super::backend::{
    execution,
    runtime::user::{Frame, step},
};
use crate::{memory::mmu::treaty::Context, processor::treaty::user::Image};

pub(in crate::processor) struct User {
    context: Context,
    image: Image,
    frame: Frame,
}

impl User {
    pub(in crate::processor) fn new(image: Image, context: Context) -> Option<Self> {
        if !supports(context) {
            return None;
        }
        let mut frame = Frame::EMPTY;
        (execution().user.initial)(
            &mut frame,
            image.entry,
            image.stack,
            [image.arguments, image.argument_count],
        );
        let user = Self {
            image,
            context,
            frame,
        };
        user.in_code().then_some(user)
    }
    fn in_code(&self) -> bool {
        (execution().user.in_code)(
            &self.frame,
            self.image.executable.0..self.image.executable.1,
        )
    }
    pub(in crate::processor) unsafe fn step(mut self) -> Option<Self> {
        if !self.in_code() {
            return None;
        }
        unsafe { step(self.context, &mut self.frame) }?;
        Some(self)
    }
    pub(in crate::processor) fn pc(&self) -> u64 {
        (execution().user.position)(&self.frame).0 as u64
    }
    pub(in crate::processor) fn call(&self) -> Option<(u64, [u64; 6])> {
        (execution().user.call)(
            &self.frame,
            0,
            self.image.executable.0..self.image.executable.1,
        )
    }
    pub(in crate::processor) fn reply(mut self, words: [u64; 3]) -> Option<Self> {
        self.call()?;
        (execution().user.reply)(&mut self.frame, words);
        Some(self)
    }
}
