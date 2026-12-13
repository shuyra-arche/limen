//! Native User execution as observed by the trusted dispatcher.
//! No selector is interpreted and no scheduling authority is stored here.

/// Addresses of one immutable program, supplied by the original root owner.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Image {
    pub entry: usize,
    pub stack: usize,
    pub arguments: usize,
    pub argument_count: usize,
    pub executable: (usize, usize),
    pub writable_stack: (usize, usize),
    pub readonly: (usize, usize),
}

impl Image {
    pub fn valid(self) -> bool {
        let (code, code_end) = self.executable;
        let (stack, stack_end) = self.writable_stack;
        let (data, data_end) = self.readonly;
        let disjoint = |a: (usize, usize), b: (usize, usize)| a.1 <= b.0 || b.1 <= a.0;
        code != 0
            && code <= self.entry
            && self.entry.is_multiple_of(2)
            && self.entry.checked_add(4).is_some_and(|end| end <= code_end)
            && self.stack.is_multiple_of(16)
            && self.stack <= stack_end
            && stack != 0
            && self.stack.checked_sub(16).is_some_and(|low| low >= stack)
            && data != 0
            && data < data_end
            && disjoint(self.executable, self.writable_stack)
            && disjoint(self.executable, self.readonly)
            && disjoint(self.writable_stack, self.readonly)
            && match self.argument_count {
                0 => self.arguments == 0,
                count => {
                    self.arguments >= data
                        && self.arguments.is_multiple_of(8)
                        && count
                            .checked_mul(8)
                            .and_then(|bytes| self.arguments.checked_add(bytes))
                            .is_some_and(|end| end <= data_end)
                }
            }
    }
}

pub const fn supported() -> bool {
    cfg!(any(limen_image = "elf", limen_image = "pecoff"))
}

mod live {
    use super::Image;
    #[cfg(limen_image = "pecoff")]
    use crate::processor::execution::runtime::integer_user as integer;
    use crate::{memory::mmu::treaty::Context, processor::treaty::LocalExecution};

    #[cfg(limen_image = "elf")]
    use crate::{
        memory::mmu::internal::riscv64::context::Context as NativeContext,
        processor::execution::runtime::{
            NativeUserStep, RuntimeTrap, UserCapture, UserContinuation, UserMemory, UserStart,
        },
    };

    /// Neither this object nor a captured call is an admission grant.
    pub struct Ready {
        #[cfg(limen_image = "elf")]
        native: UserContinuation,
        #[cfg(limen_image = "pecoff")]
        native: integer::User,
        #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
        unavailable: core::convert::Infallible,
    }

    pub struct Capture {
        #[cfg(limen_image = "elf")]
        native: UserCapture,
        #[cfg(limen_image = "pecoff")]
        native: integer::User,
        #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
        unavailable: core::convert::Infallible,
    }

    pub enum Step {
        Trap(Capture),
        Recheck(Ready),
        Interrupted { next: Option<Ready>, pc: u64 },
    }

    pub enum FundedStep {
        Trap(Capture),
        Interrupted { next: Option<Ready>, pc: u64 },
    }

    pub fn funded_supported(context: Context) -> bool {
        #[cfg(limen_image = "elf")]
        {
            context_supported(context)
                && RuntimeTrap::current().is_some_and(RuntimeTrap::supports_funded_user)
        }
        #[cfg(not(limen_image = "elf"))]
        {
            let _ = context;
            false
        }
    }

    pub fn context_supported(context: Context) -> bool {
        #[cfg(limen_image = "elf")]
        {
            context.is_current()
                && RuntimeTrap::current().is_some()
                && NativeContext::current().and_then(NativeContext::mode)
                    == Some(crate::memory::mmu::internal::riscv64::format::Format::Sv39)
        }
        #[cfg(limen_image = "pecoff")]
        {
            integer::supports(context)
        }
        #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
        {
            let _ = context;
            false
        }
    }

    /// # Safety
    /// The original continuing owner holds the validated User image and
    /// its original address ranges through every native use.
    pub unsafe fn prepare(image: Image, context: Context, funded: bool) -> Option<Ready> {
        #[cfg(limen_image = "elf")]
        {
            if !context.is_current() {
                return None;
            }
            let root = NativeContext::current()?;
            let runtime = RuntimeTrap::current()?;
            let memory = UserMemory {
                root,
                executable: image.executable.0..image.executable.1,
                stack: image.writable_stack.0..image.writable_stack.1,
            };
            let start = UserStart {
                entry: image.entry,
                stack: image.stack,
                arguments: [image.arguments, image.argument_count],
            };
            let native = unsafe {
                if funded {
                    runtime.prepare_funded_user(memory, start)
                } else {
                    runtime.prepare_user(memory, start)
                }
            }
            .ok()?;
            Some(Ready { native })
        }
        #[cfg(limen_image = "pecoff")]
        {
            if funded {
                return None;
            }
            Some(Ready {
                native: integer::User::new(image, context)?,
            })
        }
        #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
        {
            let _ = (image, context, funded);
            None
        }
    }

    impl Ready {
        /// The caller holds the original execution gate for this paid User
        /// step. The timer remains in the dispatcher throughout the step.
        pub unsafe fn enter_funded<O: Copy + Eq>(
            self,
            local: &LocalExecution<'_, O>,
            occupancy: O,
        ) -> Option<FundedStep> {
            #[cfg(limen_image = "elf")]
            {
                if local.accounting().observed() != Ok(Some(occupancy))
                    || local.running() != Some(occupancy)
                {
                    return None;
                }
                let clock = local.accounting().qualification()?.timing.clock();
                let comparison = {
                    let mut timer = local.accounting().timer()?;
                    clock.count_for(timer.coverage().ok()?)?
                };
                let runtime = RuntimeTrap::current()?;
                let capture = unsafe { runtime.capture_funded_user(self.native) }?;
                if !capture.timer_interrupted() {
                    return Some(FundedStep::Trap(Capture { native: capture }));
                }
                // Require a real U-origin timer trap, live pending delivery,
                // and the exact, still-covered original hardware comparison.
                let mut timer = local.accounting().timer()?;
                if clock.count_for(timer.coverage().ok()?)? != comparison
                    || !capture.original_timer_pending()
                    || !timer.due().ok()?
                {
                    return None;
                }
                unsafe { timer.stop_due() }.ok()?;
                let pc = capture.report().pc as u64;
                let next = capture
                    .resume_interrupt()
                    .ok()
                    .map(|native| Ready { native });
                Some(FundedStep::Interrupted { next, pc })
            }
            #[cfg(limen_image = "pecoff")]
            {
                let _ = (local, occupancy);
                None
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            {
                let _ = (local, occupancy);
                match self.unavailable {}
            }
        }

        /// # Safety
        /// Caller revalidated the exact running execution and actual image
        /// authorization. Its trusted storage survives the native step.
        pub unsafe fn enter(self) -> Option<Step> {
            #[cfg(limen_image = "elf")]
            {
                let runtime = RuntimeTrap::current()?;
                Some(match unsafe { runtime.step_published_user(self.native) }? {
                    NativeUserStep::Trap(native) => Step::Trap(Capture { native }),
                    NativeUserStep::Recheck(native) => Step::Recheck(Ready { native }),
                    NativeUserStep::Interrupted { next, pc } => Step::Interrupted {
                        next: next.map(|native| Ready { native }),
                        pc: pc as u64,
                    },
                })
            }
            #[cfg(limen_image = "pecoff")]
            {
                Some(Step::Trap(Capture {
                    native: unsafe { self.native.step() }?,
                }))
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            match self.unavailable {}
        }
    }

    impl Capture {
        pub fn call(&self) -> Option<(u64, [u64; 6])> {
            #[cfg(any(limen_image = "elf", limen_image = "pecoff"))]
            {
                self.native.call()
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            match self.unavailable {}
        }

        pub fn page_fault(&self) -> Option<crate::processor::treaty::PageFaultReport> {
            #[cfg(limen_image = "elf")]
            {
                self.native.page_fault()
            }
            #[cfg(limen_image = "pecoff")]
            {
                None
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            match self.unavailable {}
        }

        /// Leave through the exact dispatcher. A retained fault returns to
        /// this stack only after the original recovery owners admit a retry.
        ///
        /// # Safety
        /// The caller owns this exact occupied supervisor continuation and
        /// its native context. No guard may cross the cooperative switch.
        pub unsafe fn depart_page_fault<Occupancy: Copy + Eq>(
            self,
            local: &crate::processor::treaty::LocalExecution<'_, Occupancy>,
            occupancy: Occupancy,
            continuation: &crate::processor::treaty::Continuation,
            retained: bool,
        ) -> Option<Ready> {
            #[cfg(limen_image = "elf")]
            {
                let report = self.native.page_fault()?;
                if !unsafe {
                    local.depart_user_page_fault(occupancy, continuation, report, retained)
                } {
                    return None;
                }
                assert!(retained, "terminal User fault resumed");
                Some(Ready {
                    native: self.native.retry().ok()?,
                })
            }
            #[cfg(limen_image = "pecoff")]
            {
                let _ = (local, occupancy, continuation, retained);
                None
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            {
                let _ = (local, occupancy, continuation, retained);
                match self.unavailable {}
            }
        }

        pub fn pc(&self) -> u64 {
            #[cfg(limen_image = "elf")]
            {
                self.native.report().pc as u64
            }
            #[cfg(limen_image = "pecoff")]
            {
                self.native.pc()
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            match self.unavailable {}
        }

        pub fn reply(self, words: [u64; 3]) -> Option<Ready> {
            #[cfg(limen_image = "elf")]
            {
                Some(Ready {
                    native: self.native.reply(words).ok()?,
                })
            }
            #[cfg(limen_image = "pecoff")]
            {
                Some(Ready {
                    native: self.native.reply(words)?,
                })
            }
            #[cfg(not(any(limen_image = "elf", limen_image = "pecoff")))]
            {
                let _ = words;
                match self.unavailable {}
            }
        }
    }
}

pub use live::{FundedStep, Step, context_supported, funded_supported, prepare};
